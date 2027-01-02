// One boot uses an exact owner-selected upstream. An owner may delegate external
// destination policy to the trusted upstream, while local/literal targets stay denied.
// The guest cannot supply an
// upstream address, headers, credentials, DNS request or an executable.
#[path = "../../../proxy_io.rs"]
mod wire;
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream},
    os::unix::net::UnixStream,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use wire::invalid;
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Protocol {
    Http,
    Socks5,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Destination {
    destination: String,
    port: u16,
}
impl Destination {
    fn target(&self) -> String { format!("{}:{}", self.destination, self.port) }
    fn valid(&self) -> bool {
        let host = &self.destination;
        let label = |s: &str| !s.is_empty() && s.len() <= 63 && !s.starts_with('-') && !s.ends_with('-') && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
        self.port != 0 && host.len() <= 253 && host.contains('.') && host.split('.').all(label)
            && host.rsplit('.').next().is_some_and(|s| s.bytes().any(|b| b.is_ascii_lowercase()))
            && !["localhost", "local", "localdomain", "internal", "home", "lan"].iter().any(|x| host.ends_with(&format!(".{x}")))
    }
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials { username: String, password: String }
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Route {
    protocol: Protocol,
    proxy_port: u16,
    #[serde(default)]
    destination: String,
    #[serde(default)]
    port: u16,
    #[serde(default)]
    policy: Option<String>,
    #[serde(default)]
    proxy_host: Option<Ipv4Addr>,
    #[serde(default)]
    additional: Vec<Destination>,
    #[serde(default)]
    credentials: Option<Credentials>,
}
impl Route {
    pub(crate) fn parse(data: Value) -> Result<Self> {
        let r: Self = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        let main = r.primary();
        let addr = r.address();
        // No DNS resolution of the upstream. Only a fixed owner-selected
        // IPv4 endpoint, loopback or ordinary public unicast, never LAN.
        let forbidden = !addr.is_loopback() && (addr.is_private() || addr.is_link_local()
            || addr.is_multicast() || addr.is_unspecified() || addr.is_broadcast()
            || addr.octets()[0] == 0 || addr.octets()[0] >= 224
            || (addr.octets()[0] == 100 && (64..=127).contains(&addr.octets()[1])));
        let upstream_policy = r.policy.as_deref()==Some("upstream");
        let bad_targets = if upstream_policy {
            !r.destination.is_empty() || r.port != 0 || !r.additional.is_empty()
        } else {
            r.policy.is_some() || !main.valid() || r.additional.len() > 31
                || r.additional.iter().enumerate().any(|(i,d)| !d.valid() || *d == main || r.additional[..i].contains(d))
        };
        if r.proxy_port == 0 || (addr.is_loopback() && r.proxy_port < 1024) || forbidden
            || bad_targets
            || r.credentials.as_ref().is_some_and(|c| (matches!(r.protocol,Protocol::Http) && c.username.contains(':'))
                || c.username.is_empty() || c.password.is_empty() || c.username.len() > 255 || c.password.len() > 255
                || c.username.bytes().chain(c.password.bytes()).any(|b| b.is_ascii_control())) {
            return Err(Error::Project("Нужен корректный адрес прокси и список точных разрешённых доменов и портов"));
        }
        Ok(r)
    }
    pub(super) fn address(&self) -> Ipv4Addr { self.proxy_host.unwrap_or(Ipv4Addr::LOCALHOST) }
    fn primary(&self) -> Destination { Destination { destination: self.destination.clone(), port: self.port } }
    fn select(&self, bytes: &[u8]) -> Option<Destination> {
        if self.policy.as_deref()==Some("upstream"){
            let raw=std::str::from_utf8(bytes).ok()?;
            let (host,port)=raw.rsplit_once(':')?;
            let d=Destination{destination:host.to_owned(),port:port.parse().ok()?};
            // No direct DNS or arbitrary endpoint: the fixed proxy alone
            // resolves validated external domain names and enforces its ACL.
            return (d.valid() && d.target()==raw).then_some(d);
        }
        let primary = self.primary();
        if bytes == primary.target().as_bytes() { return Some(primary); }
        self.additional.iter().find(|d| bytes == d.target().as_bytes()).cloned()
    }
    pub(crate) fn review(&self) -> Value {
        // Deliberately construct a public projection. Never serialize credentials.
        let mut route = if self.policy.as_deref()==Some("upstream"){
            json!({"protocol":self.protocol,"proxy_port":self.proxy_port,"policy":"upstream"})
        }else{json!({"protocol":self.protocol,"proxy_port":self.proxy_port,"destination":self.destination,"port":self.port})};
        if let Some(addr) = self.proxy_host { route["proxy_host"] = json!(addr); }
        if !self.additional.is_empty() { route["additional"] = json!(self.additional); }
        if self.credentials.is_some() { route["authenticated"] = json!(true); }
        json!({"route":route,"upstream":self.address(),"guest":match self.protocol{Protocol::Http=>"http://127.0.0.1:3128",Protocol::Socks5=>"socks5h://127.0.0.1:1080"},"single_boot":true})
    }
    fn connect(&self, target: &Destination, lease: &Lease) -> io::Result<TcpStream> {
        let address = SocketAddr::from((self.address(), self.proxy_port));
        let mut tcp = TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
        lease.bind(&tcp)?;
        let deadline = Instant::now() + Duration::from_secs(4);
        tcp.set_write_timeout(Some(Duration::from_secs(2)))?;
        let read = |tcp: &mut TcpStream, buf: &mut [u8]| -> io::Result<()> {
            for b in buf {
                let left = deadline
                    .checked_duration_since(Instant::now())
                    .ok_or_else(invalid)?;
                tcp.set_read_timeout(Some(left))?;
                tcp.read_exact(std::slice::from_mut(b))?;
            }
            Ok(())
        };
        match self.protocol {
            Protocol::Http => {
                let target = target.target();
                write!(tcp, "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n")?;
                if let Some(c)=&self.credentials {
                    let mut raw=c.username.as_bytes().to_vec();
                    raw.push(b':');raw.extend_from_slice(c.password.as_bytes());
                    let encoded=super::local::encode_base64(&raw);
                    raw.fill(0);
                    // Sent only to the pinned proxy endpoint, never the destination.
                    write!(tcp,"Proxy-Authorization: Basic {encoded}\r\n")?;
                }
                tcp.write_all(b"\r\n")?;
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    if head.len() >= 8192 {
                        return Err(invalid());
                    }
                    let mut b = [0];
                    read(&mut tcp, &mut b)?;
                    head.push(b[0]);
                }
                if !head.starts_with(b"HTTP/1.1 200 ") && !head.starts_with(b"HTTP/1.0 200 ") {
                    return Err(invalid());
                }
            }
            Protocol::Socks5 => {
                let method = if self.credentials.is_some() { 2 } else { 0 };
                tcp.write_all(&[5, 1, method])?;
                let mut hello = [0; 2];
                read(&mut tcp, &mut hello)?;
                if hello != [5, method] {
                    return Err(invalid());
                }
                if let Some(c) = &self.credentials {
                    let mut auth = vec![1, c.username.len() as u8];
                    auth.extend_from_slice(c.username.as_bytes());
                    auth.push(c.password.len() as u8);
                    auth.extend_from_slice(c.password.as_bytes());
                    let sent = tcp.write_all(&auth);
                    auth.fill(0);
                    sent?;
                    read(&mut tcp, &mut hello)?;
                    if hello != [1, 0] { return Err(invalid()); }
                }
                let mut req = vec![5, 1, 0, 3, target.destination.len() as u8];
                req.extend_from_slice(target.destination.as_bytes());
                req.extend_from_slice(&target.port.to_be_bytes());
                tcp.write_all(&req)?;
                let mut header = [0; 4];
                read(&mut tcp, &mut header)?;
                if header[..3] != [5, 0, 0] {
                    return Err(invalid());
                }
                let n = match header[3] {
                    1 => 4,
                    4 => 16,
                    3 => {
                        let mut b = [0];
                        read(&mut tcp, &mut b)?;
                        if b[0] == 0 {
                            return Err(invalid());
                        }
                        b[0] as usize
                    }
                    _ => return Err(invalid()),
                };
                read(&mut tcp, &mut vec![0; n + 2])?;
            }
        }
        tcp.set_read_timeout(None)?;
        Ok(tcp)
    }
}
#[derive(Default)]
struct State {
    stop: AtomicBool,
    ready: AtomicU8,
    connected: AtomicU64,
    denied: AtomicU64,
    failed: AtomicU64,
    active: AtomicU8,
    upstream: Mutex<[Option<TcpStream>; 2]>,
}
const ORDER: Ordering = Ordering::SeqCst;
impl State {
    fn revoke(&self) {
        self.stop.store(true, ORDER);
        for s in self
            .upstream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .flatten()
        {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}
// Include upstream negotiation in revocation, not just established streams.
struct Lease<'a>(&'a State, usize);
impl Lease<'_> {
    fn bind(&self, tcp: &TcpStream) -> io::Result<()> {
        let mut slots = self.0.upstream.lock().map_err(|_| invalid())?;
        if self.0.stop.load(ORDER) || slots[self.1].is_some() {
            return Err(invalid());
        }
        slots[self.1] = Some(tcp.try_clone()?);
        Ok(())
    }
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.0.upstream.lock().unwrap_or_else(|e| e.into_inner())[self.1] = None;
    }
}
fn serve(mut stream: UnixStream, r: Route, state: Arc<State>, lane: usize) -> io::Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut hello = [0; 4];
    stream.read_exact(&mut hello)?;
    if &hello != b"LYR1" {
        return Err(invalid());
    }
    stream.write_all(&[match r.protocol {
        Protocol::Http => 1,
        Protocol::Socks5 => 2,
    }])?;
    let mut ready = [0];
    stream.read_exact(&mut ready)?;
    if ready != [b'R'] {
        return Err(invalid());
    }
    state.ready.fetch_add(1, ORDER);
    let mut data = [0; 260];
    loop {
        let n = wire::receive(&mut stream, &mut data)?;
        if state.stop.load(ORDER) {
            return Ok(());
        }
        let Some(target) = r.select(&data[..n]) else {
            state.denied.fetch_add(1, ORDER);
            stream.write_all(&[0])?;
            continue;
        };
        let lease = Lease(&state, lane);
        let Ok(tcp) = r.connect(&target, &lease) else {
            state.failed.fetch_add(1, ORDER);
            stream.write_all(&[0])?;
            continue;
        };
        if state.stop.load(ORDER) {
            return Ok(());
        }
        stream.write_all(&[1])?;
        state.connected.fetch_add(1, ORDER);
        state.active.fetch_add(1, ORDER);
        let result = wire::tunnel(&mut stream, tcp);
        state.active.fetch_sub(1, ORDER);
        result?;
    }
}
pub(crate) struct Link {
    route: Route,
    state: Arc<State>,
    streams: Vec<UnixStream>,
    workers: Vec<JoinHandle<()>>,
}
impl Link {
    pub(crate) fn attach(dir: &Path, pid: u32, route: Route) -> Result<Self> {
        let mut link = Self {
            route,
            state: Arc::default(),
            streams: vec![],
            workers: vec![],
        };
        for i in 0..2 {
            let path = dir.join(format!("proxy{i}.sock"));
            let stream = UnixStream::connect(path)?;
            crate::qmp_registry::ordinary_console::peer(&stream, pid)?;
            link.streams.push(stream.try_clone()?);
        }
        for (lane, stream) in link.streams.iter().enumerate() {
            let others = link
                .streams
                .iter()
                .map(UnixStream::try_clone)
                .collect::<io::Result<Vec<_>>>()?;
            let socket = stream.try_clone()?;
            let state = link.state.clone();
            let r = link.route.clone();
            link.workers.push(
                thread::Builder::new()
                    .name("vm-approved-proxy".into())
                    .spawn(move || {
                        let _ = serve(socket, r, state.clone(), lane);
                        state.revoke();
                        for stream in others {
                            let _ = stream.shutdown(Shutdown::Both);
                        }
                    })?,
            );
        }
        Ok(link)
    }
    pub(super) fn active_address(&self) -> Option<Ipv4Addr> {
        (!self.state.stop.load(ORDER) && !self.workers.iter().any(|t| t.is_finished()))
            .then(|| self.route.address())
    }
    pub(crate) fn view(&self) -> Value {
        let s = &self.state;
        let mut v = self.route.review();
        v["status"] = json!(
            if s.stop.load(ORDER) || self.workers.iter().any(|t| t.is_finished()) {
                "closed"
            } else if s.ready.load(ORDER) == 2 {
                "listening"
            } else {
                "waiting"
            }
        );
        v["active"] = json!(s.active.load(ORDER));
        v["connected"] = json!(s.connected.load(ORDER));
        v["failed"] = json!(s.failed.load(ORDER));
        v["denied"] = json!(s.denied.load(ORDER));
        v
    }
    pub(crate) fn cancel(&self) {
        self.state.revoke();
        for stream in &self.streams {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
    pub(crate) fn close(&mut self) -> Result<()> {
        self.cancel();
        let mut failed = false;
        for worker in self.workers.drain(..) {
            failed |= worker.join().is_err();
        }
        if failed {
            return Err(Error::State("Proxy cleanup uncertain"));
        }
        Ok(())
    }
}
impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deny_unscoped_routes() {
        let good = json!({"protocol":"http","proxy_port":12345,"destination":"service.example","port":443});
        assert!(Route::parse(good.clone()).is_ok());
        for (k, v) in [
            ("destination", json!("localhost")),
            ("destination", json!("test.local")),
            ("destination", json!("127.0.0.1")),
            ("destination", json!("service.example\r\n")),
            ("destination", json!("*.example")),
            ("proxy_port", json!(22)),
            ("port", json!(0)),
            ("protocol", json!("direct")),
            ("proxy_host", json!("example.com")),
            ("password", json!("x")),
        ] {
            let mut bad = good.clone();
            bad[k] = v;
            assert!(Route::parse(bad).is_err());
        }
    }
    #[test]
    fn multi_destination_authenticated_socks5_and_redacted_review() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let worker = thread::spawn(move || {
            for (host, port) in [("service.example",443u16),("assets.example",8443u16)] {
                let (mut socket, _) = server.accept().unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut hello = [0;3]; socket.read_exact(&mut hello).unwrap();
                assert_eq!(hello,[5,1,2]); socket.write_all(&[5,2]).unwrap();
                let mut creds = [0;12]; socket.read_exact(&mut creds).unwrap();
                assert_eq!(&creds,b"\x01\x04user\x05dummy");
                socket.write_all(&[1,0]).unwrap();
                let mut request = vec![0;7+host.len()]; socket.read_exact(&mut request).unwrap();
                let mut expected = vec![5,1,0,3,host.len() as u8];
                expected.extend_from_slice(host.as_bytes()); expected.extend_from_slice(&port.to_be_bytes());
                assert_eq!(request,expected);
                socket.write_all(&[5,0,0,1,0,0,0,0,0,0]).unwrap();
            }
        });
        let config=json!({"protocol":"socks5","proxy_port":port,"proxy_host":"127.0.0.1","destination":"service.example","port":443,
            "additional":[{"destination":"assets.example","port":8443}],"credentials":{"username":"user","password":"dummy"}});
        let route=Route::parse(config.clone()).unwrap();
        let view=route.review(); assert_eq!(view["route"]["authenticated"],true);
        assert!(!view.to_string().contains("dummy")); assert!(!view.to_string().contains("credentials"));
        assert!(route.select(b"assets.example:443").is_none());
        assert!(route.select(b"unknown.example:443").is_none());
        let state=State::default();
        for bytes in [b"service.example:443".as_slice(), b"assets.example:8443".as_slice()] {
            let lease=Lease(&state,0);
            let tcp=route.connect(&route.select(bytes).unwrap(),&lease).unwrap(); drop(tcp);
        }
        worker.join().unwrap();
        for (k,v) in [("proxy_host",json!("192.168.1.1")),("proxy_host",json!("169.254.169.254")),("protocol",json!("unknown")),("additional",json!([{"destination":"service.example","port":443}])),("credentials",json!({"username":"","password":"x"}))] {
            let mut bad=config.clone(); bad[k]=v; assert!(Route::parse(bad).is_err());
        }
        let mut external=config; external["proxy_host"]=json!("203.0.113.42");
        assert!(Route::parse(external).is_ok()); // syntax only; never dial a real upstream in tests
    }

    #[test]
    fn persistent_upstream_policy_external_dns_only_no_secret_projection(){
        let r=Route::parse(json!({"protocol":"socks5","proxy_port":3128,"policy":"upstream","credentials":{"username":"u","password":"private"}})).unwrap();
        for host in [b"service.example:443".as_slice(), b"other.example:80"]{assert!(r.select(host).is_some());}
        for host in [b"localhost:443".as_slice(),b"127.0.0.1:443",b"a.local:443",b"foo.internal:80",b"evil.example:0",b"evil.example:0443",b"evil.example:443\r\n",b"[::1]:443"]{assert!(r.select(host).is_none());}
        assert_eq!(r.review()["route"]["policy"],"upstream");assert!(!r.review().to_string().contains("private"));
        assert!(Route::parse(json!({"protocol":"http","proxy_port":3128,"policy":"upstream","destination":"service.example","port":443})).is_err());
    }
    #[test]
    fn authenticated_http_connect_to_fixed_proxy(){
        let server=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port=server.local_addr().unwrap().port();
        let worker=thread::spawn(move||{
            let(mut socket,_)=server.accept().unwrap();socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request=Vec::new();while !request.ends_with(b"\r\n\r\n"){let mut b=[0];socket.read_exact(&mut b).unwrap();request.push(b[0]);}
            assert_eq!(request,b"CONNECT service.example:443 HTTP/1.1\r\nHost: service.example:443\r\nProxy-Authorization: Basic dTpw\r\n\r\n");
            socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
        });
        let r=Route::parse(json!({"protocol":"http","proxy_port":port,"policy":"upstream","credentials":{"username":"u","password":"p"}})).unwrap();
        let state=State::default();let lease=Lease(&state,0);
        drop(r.connect(&r.select(b"service.example:443").unwrap(),&lease).unwrap());worker.join().unwrap();
    }

}

#[cfg(test)]
mod wire_tests {
    use super::*;
    #[test]
    fn framing_rejects_truncation_excess_and_desync() {
        let mut data = [0; 260];
        for source in [vec![0], vec![0, 2, 1], vec![1, 5], vec![255, 255]] {
            assert!(wire::receive(&mut source.as_slice(), &mut data).is_err());
        }
        let mut message = Vec::new();
        assert!(wire::frame(&mut message, &[0; wire::CHUNK + 1]).is_err());
        assert!(message.is_empty());
        wire::frame(&mut message, b"test").unwrap();
        wire::frame(&mut message, &[]).unwrap();
        let mut input = message.as_slice();
        assert_eq!(wire::receive(&mut input, &mut data).unwrap(), 4);
        assert_eq!(&data[..4], b"test");
        assert_eq!(wire::receive(&mut input, &mut data).unwrap(), 0);
        assert!(input.is_empty());
    }
    #[test]
    fn synthetic_guest_cannot_inject_headers_or_request_a_second_destination() {
        let route=Route::parse(json!({"protocol":"socks5","proxy_port":12345,"destination":"service.example","port":443})).unwrap();
        let state = Arc::new(State::default());
        let observer = state.clone();
        let (mut client, server) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let thread = thread::spawn(move || serve(server, route, state, 0));
        client.write_all(b"LYR1").unwrap();
        let mut reply = [0];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(reply, [2]);
        client.write_all(b"R").unwrap();
        for bad in [
            "service.example:444",
            "other.example:443",
            "service.example:443\r\nHost: other",
            "service.example:443\0",
            "127.0.0.1:443",
        ] {
            wire::frame(&mut client, bad.as_bytes()).unwrap();
            client.read_exact(&mut reply).unwrap();
            assert_eq!(reply, [0]);
        }
        assert_eq!(observer.denied.load(ORDER), 5);
        assert_eq!(observer.failed.load(ORDER), 0);
        assert_eq!(observer.connected.load(ORDER), 0);
        drop(client);
        assert!(thread.join().unwrap().is_err());
    }
}
