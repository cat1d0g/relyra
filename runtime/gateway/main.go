// QEMU Ethernet endpoint. All upstream TCP sockets come from the private
// SOCKS broker. There is deliberately no Internet dialer in this process.
package main

import (
	"context"
	"encoding/binary"
	"fmt"
	"io"
	"net"
	"net/netip"
	"os"
	"syscall"
	"time"

	"gvisor.dev/gvisor/pkg/buffer"
	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/adapters/gonet"
	"gvisor.dev/gvisor/pkg/tcpip/header"
	"gvisor.dev/gvisor/pkg/tcpip/link/channel"
	"gvisor.dev/gvisor/pkg/tcpip/link/ethernet"
	"gvisor.dev/gvisor/pkg/tcpip/network/arp"
	"gvisor.dev/gvisor/pkg/tcpip/network/ipv4"
	"gvisor.dev/gvisor/pkg/tcpip/stack"
	"gvisor.dev/gvisor/pkg/tcpip/transport/tcp"
	"gvisor.dev/gvisor/pkg/tcpip/transport/udp"
	"gvisor.dev/gvisor/pkg/waiter"
)

var router = netip.MustParseAddr("192.0.2.1")
var guest = netip.MustParseAddr("192.0.2.2")
var resolver = netip.MustParseAddrPort("1.1.1.1:53")
var slots = make(chan struct{}, 256)

// Keep the control socket open so the broker can revoke the connection
// with shutdown(2) even after passing its descriptor.
func outbound(dst netip.AddrPort, use func(net.Conn)) {
	select {
	case slots <- struct{}{}:
		defer func() { <-slots }()
	default:
		return
	}
	if dst.Addr() == router && dst.Port() == 53 {
		dst = resolver
	}
	if !dst.Addr().Is4() || !dst.Addr().IsGlobalUnicast() || dst.Addr().IsPrivate() || dst.Port() == 0 {
		return
	}
	ctrl, err := net.DialUnix("unix", nil, &net.UnixAddr{Name: os.Args[2], Net: "unix"})
	if err != nil {
		return
	}
	defer ctrl.Close()
	ctrl.SetDeadline(time.Now().Add(15 * time.Second))
	ip := dst.Addr().As4()
	if _, err = ctrl.Write(binary.BigEndian.AppendUint16(append([]byte("T"), ip[:]...), dst.Port())); err != nil {
		return
	}
	oob := make([]byte, syscall.CmsgSpace(4))
	_, n, _, _, err := ctrl.ReadMsgUnix(make([]byte, 1), oob)
	if err != nil {
		return
	}
	msgs, err := syscall.ParseSocketControlMessage(oob[:n])
	if err != nil || len(msgs) != 1 {
		return
	}
	fds, err := syscall.ParseUnixRights(&msgs[0])
	if err != nil || len(fds) != 1 {
		return
	}
	file := os.NewFile(uintptr(fds[0]), "socks")
	remote, err := net.FileConn(file)
	file.Close()
	if err != nil {
		return
	}
	defer remote.Close()
	use(remote)
}

func relay(a, b net.Conn) {
	done := make(chan struct{})
	go func() { io.Copy(a, b); a.Close(); b.Close(); close(done) }()
	io.Copy(b, a)
	a.Close()
	b.Close()
	<-done
}

func forward(req *tcp.ForwarderRequest) {
	accepted := false
	defer func() {
		if !accepted {
			req.Complete(true)
		}
	}()
	// Only acknowledge the guest SYN after the SOCKS CONNECT succeeds.
	outbound(req.ID().Local, func(remote net.Conn) {
		var w waiter.Queue
		ep, e := req.CreateEndpoint(&w)
		accepted = true
		req.Complete(e != nil)
		if e == nil {
			relay(gonet.NewTCPConn(&w, ep), remote)
		}
	})
}

// Keep the system resolver usable even on TCP-only proxies.
func dns(conn net.PacketConn) {
	for {
		buf := make([]byte, 4098)
		n, addr, err := conn.ReadFrom(buf[2:])
		if err != nil {
			return
		}
		if n < 12 {
			continue
		}
		binary.BigEndian.PutUint16(buf, uint16(n))
		go outbound(resolver, func(c net.Conn) {
			c.SetDeadline(time.Now().Add(6 * time.Second))
			if _, err := c.Write(buf[:n+2]); err != nil {
				return
			}
			if _, err := io.ReadFull(c, buf[:2]); err != nil {
				return
			}
			size := int(binary.BigEndian.Uint16(buf))
			if size < 12 || size > len(buf) {
				return
			}
			if _, err := io.ReadFull(c, buf[:size]); err == nil {
				conn.WriteTo(buf[:size], addr)
			}
		})
	}
}

// One connected guest endpoint per flow. No host UDP socket is available here.
func forwardUDP(req *udp.ForwarderRequest) bool {
	dst := req.ID().Local
	if !dst.Addr().Is4() || !dst.Addr().IsGlobalUnicast() || dst.Addr().IsPrivate() || dst.Port() == 0 {
		return false
	}
	select {
	case slots <- struct{}{}:
	default:
		return false
	}
	var w waiter.Queue
	ep, e := req.CreateEndpoint(&w)
	if e != nil {
		<-slots
		return false
	}
	go func() {
		defer func() { <-slots }()
		vm := gonet.NewUDPConn(&w, ep)
		defer vm.Close()
		ctrl, err := net.DialUnix("unix", nil, &net.UnixAddr{Name: os.Args[2], Net: "unix"})
		if err != nil {
			return
		}
		defer ctrl.Close()
		ip := dst.Addr().As4()
		if _, err = ctrl.Write(binary.BigEndian.AppendUint16(append([]byte("U"), ip[:]...), dst.Port())); err != nil {
			return
		}
		go func() {
			defer vm.Close()
			data := make([]byte, 65535)
			for {
				if _, err := io.ReadFull(ctrl, data[:2]); err != nil {
					return
				}
				n := int(binary.BigEndian.Uint16(data))
				if _, err := io.ReadFull(ctrl, data[:n]); err != nil {
					return
				}
				if _, err := vm.Write(data[:n]); err != nil {
					return
				}
			}
		}()
		data := make([]byte, 65537)
		for {
			n, err := vm.Read(data[2:])
			if err != nil {
				return
			}
			binary.BigEndian.PutUint16(data, uint16(n))
			if _, err = ctrl.Write(data[:n+2]); err != nil {
				return
			}
		}
	}()
	return true
}

func ssh(s *stack.Stack, listener net.Listener) {
	for {
		client, err := listener.Accept()
		if err != nil {
			return
		}
		go func() {
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			defer cancel()
			vm, err := gonet.DialContextTCP(ctx, s, tcpip.FullAddress{NIC: 1, Addr: guest, Port: 22}, ipv4.ProtocolNumber)
			if err != nil {
				client.Close()
				return
			}
			relay(client, vm)
		}()
	}
}

func check(e any) {
	if e != nil {
		panic(e)
	}
}

func main() {
	s := stack.New(stack.Options{
		NetworkProtocols:   []stack.NetworkProtocolFactory{ipv4.NewProtocol, arp.NewProtocol},
		TransportProtocols: []stack.TransportProtocolFactory{tcp.NewProtocol, udp.NewProtocol},
	})
	link := channel.New(512, 1500, "\x02\x00\x00\x00\x00\x01")
	check(s.CreateNIC(1, ethernet.New(link)))
	check(s.AddProtocolAddress(1, tcpip.ProtocolAddress{Protocol: ipv4.ProtocolNumber, AddressWithPrefix: netip.PrefixFrom(router, 24)}, stack.AddressProperties{}))
	check(s.SetPromiscuousMode(1, true))
	check(s.SetSpoofing(1, true))
	s.SetRouteTable([]tcpip.Route{{Destination: header.IPv4EmptySubnet, NIC: 1}})
	s.SetTransportProtocolHandler(tcp.ProtocolNumber, tcp.NewForwarder(s, 0, 256, forward).HandlePacket)
	server, err := gonet.DialUDP(s, &tcpip.FullAddress{NIC: 1, Addr: router, Port: 53}, nil, ipv4.ProtocolNumber)
	check(err)
	go dns(server)
	s.SetTransportProtocolHandler(udp.ProtocolNumber, udp.NewForwarder(s, forwardUDP).HandlePacket)
	if os.Args[3] != "0" {
		listener, err := net.Listen("tcp4", "127.0.0.1:"+os.Args[3])
		check(err)
		go ssh(s, listener)
	}
	listener, err := net.Listen("unix", os.Args[1])
	check(err)
	go func() { io.Copy(io.Discard, os.Stdin); os.Exit(0) }()
	fmt.Println("ready")
	conn, err := listener.Accept()
	check(err)
	listener.Close()
	go func() {
		for {
			pkt := link.ReadContext(context.Background())
			view := pkt.ToView()
			frame := binary.BigEndian.AppendUint32(nil, uint32(view.Size()))
			frame = append(frame, view.AsSlice()...)
			view.Release()
			pkt.DecRef()
			if _, err := conn.Write(frame); err != nil {
				os.Exit(0)
			}
		}
	}()
	for {
		var n uint32
		if binary.Read(conn, binary.BigEndian, &n) != nil || n < 14 || n > 65535 {
			return
		}
		data := make([]byte, n)
		if _, err := io.ReadFull(conn, data); err != nil {
			return
		}
		pkt := stack.NewPacketBuffer(stack.PacketBufferOptions{Payload: buffer.MakeWithData(data)})
		link.InjectInbound(0, pkt)
		pkt.DecRef()
	}
}
