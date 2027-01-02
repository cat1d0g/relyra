//! Offline shrink for the pinned Ubuntu GPT/ext4 layout. Only private copies
//! are handed to filesystem tools; the original is atomically exchanged last.
use super::*;
use crate::state::StateRoot;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{io::Seek, path::{Path, PathBuf}};
const SECTOR: u64 = 512;
const TABLE_BYTES: usize = 128 * 128;
const TABLE_SECTORS: u64 = 32;
const HEADROOM: u64 = GIB / 2;
const WARNING: u64 = 3 * GIB;
const PENDING: &str = "disk-shrink.pending";
const LINUX_FS: [u8;16] = [0xaf,0x3d,0xc6,0x0f,0x83,0x84,0x72,0x47,0x8e,0x79,0x3d,0x69,0xd8,0x47,0x7d,0xe4];
fn unsupported() -> Error { Error::Project("Уменьшение поддерживается только для проверенной Ubuntu GPT/ext4") }
fn tool_path(names: &[&'static str]) -> Result<&'static str> {
    names.iter().copied().find(|p|fs::metadata(p).is_ok_and(|m|m.is_file()&&m.mode()&0o111!=0&&m.mode()&0o022==0&&(m.uid()==0||m.uid()==unsafe{libc::geteuid()})))
        .ok_or(Error::Project("Для уменьшения диска нужны e2fsprogs и gptfdisk"))
}
struct Tools { fsck: &'static str, resize: &'static str, gpt: &'static str }
impl Tools {
    fn current()->Result<Self>{Ok(Self{
        fsck:tool_path(&["/opt/homebrew/opt/e2fsprogs/sbin/e2fsck","/usr/local/opt/e2fsprogs/sbin/e2fsck","/usr/sbin/e2fsck","/sbin/e2fsck"] )?,
        resize:tool_path(&["/opt/homebrew/opt/e2fsprogs/sbin/resize2fs","/usr/local/opt/e2fsprogs/sbin/resize2fs","/usr/sbin/resize2fs","/sbin/resize2fs"] )?,
        gpt:tool_path(&["/opt/homebrew/bin/sgdisk","/usr/local/bin/sgdisk","/usr/sbin/sgdisk","/sbin/sgdisk"] )?,
    })}
}
pub(crate) fn available()->bool { cfg!(target_os="macos") && Tools::current().is_ok() && tool().is_ok() }
fn command(path:&Path, program:&str,args:&[&str])->Result<()> {
    use std::os::unix::process::CommandExt;
    let mut cmd=Command::new(program);
    cmd.env_clear().env("LC_ALL","C").current_dir(path).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // QEMU and filesystem tools can create files with mode 0666. Keep every
    // output private even when the owner launches Runtime with umask 022.
    // Set it in the forked child only, never on the multi-threaded Runtime.
    unsafe { cmd.pre_exec(|| { libc::umask(0o077); Ok(()) }); }
    let mut child=cmd.spawn()?;
    wait_child(&mut child,Duration::from_secs(240)).map_err(|_|Error::Project("Проверка или уменьшение копии диска не завершились"))
}
struct StageDir<'a>{state:&'a StateRoot,name:String,stage:String,identity:Id,fd:File,path:PathBuf,retain:bool}
impl<'a> StageDir<'a>{
    fn new(state:&'a StateRoot,name:&str,identity:Id)->Result<Self>{let(stage,fd,path)=state.owner_vm_disk_stage(name,identity)?;Ok(Self{state,name:name.into(),stage,identity,fd,path,retain:false})}
    fn fresh(&self,name:&str)->Result<File>{leaf(&self.fd,name,libc::O_RDWR|libc::O_CREAT|libc::O_EXCL,true)}
    fn checked(&self,name:&str,flags:i32)->Result<File>{leaf(&self.fd,name,flags,true)}
    fn remove(&self,name:&str)->Result<()>{let f=self.checked(name,libc::O_RDONLY)?;still(&self.fd,name,&f)?;let n=CString::new(name).map_err(|_|Error::Invalid)?;if unsafe{libc::unlinkat(self.fd.as_raw_fd(),n.as_ptr(),0)}!=0{return Err(io::Error::last_os_error().into());}Ok(())}
}
impl Drop for StageDir<'_>{fn drop(&mut self){if !self.retain{let _=self.state.owner_vm_disk_clean_stage(&self.name,&self.stage,self.identity,&self.fd);}}}
fn copy_region(src:&File,dst:&File,start:u64,offset:u64,bytes:u64,sparse:bool)->Result<()> {
    let mut buf=vec![0;1024*1024];let mut pos=0;let deadline=Instant::now()+Duration::from_secs(240);
    while pos<bytes{if Instant::now()>=deadline{return Err(Error::Project("Копирование диска не завершилось за допустимое время"));}
        let n=(bytes-pos).min(buf.len() as u64) as usize;src.read_exact_at(&mut buf[..n],start+pos)?;
        if !sparse||buf[..n].iter().any(|b|*b!=0){dst.write_all_at(&buf[..n],offset+pos)?;}
        pos+=n as u64;
    }Ok(())
}
fn copied(stage:&StageDir<'_>,src:&File,name:&str)->Result<File>{let out=stage.fresh(name)?;let len=src.metadata()?.len();out.set_len(len)?;copy_region(src,&out,0,0,len,true)?;out.sync_all()?;Ok(out)}
fn u32le(b:&[u8],n:usize)->u32{u32::from_le_bytes(b[n..n+4].try_into().unwrap())}
fn u64le(b:&[u8],n:usize)->u64{u64::from_le_bytes(b[n..n+8].try_into().unwrap())}
fn crc32(bytes:&[u8])->u32{let mut crc=!0u32;for &b in bytes{crc^=u32::from(b);for _ in 0..8{crc=(crc>>1)^(0xedb88320u32 & (0u32.wrapping_sub(crc&1)));}}!crc}
fn put32(b:&mut[u8],i:usize,n:u32){b[i..i+4].copy_from_slice(&n.to_le_bytes());}
fn put64(b:&mut[u8],i:usize,n:u64){b[i..i+8].copy_from_slice(&n.to_le_bytes());}
fn read_header(raw:&File,at_lba:u64,sectors:u64)->Result<[u8;512]>{
    let h=at::<512>(raw,at_lba.checked_mul(SECTOR).ok_or_else(unsupported)?)?;
    if &h[..8]!=b"EFI PART"||u32le(&h,8)!=0x00010000||u32le(&h,12)!=92||u64le(&h,24)!=at_lba||u64le(&h,32)>=sectors||u64le(&h,40)!=34||u64le(&h,48)!=sectors-34||u32le(&h,80)!=128||u32le(&h,84)!=128{return Err(unsupported());}
    let mut check=h;put32(&mut check,16,0);if crc32(&check[..92])!=u32le(&h,16){return Err(unsupported());}Ok(h)
}
struct Layout {primary:[u8;512],backup:[u8;512],table:Vec<u8>,root:usize,start:u64,end:u64,mbr:[u8;512]}
impl Layout {
    fn read(raw:&File)->Result<Self>{let size=raw.metadata()?.len();if size<3*GIB||size%SECTOR!=0{return Err(unsupported());}let sectors=size/SECTOR;
        let p=read_header(raw,1,sectors)?;let b=read_header(raw,sectors-1,sectors)?;if u64le(&p,32)!=sectors-1||u64le(&b,32)!=1||u64le(&p,72)!=2||u64le(&b,72)!=sectors-1-TABLE_SECTORS||p[56..72]!=b[56..72]{return Err(unsupported());}
        let mut table=vec![0;TABLE_BYTES];raw.read_exact_at(&mut table,2*SECTOR)?;let mut backup=vec![0;TABLE_BYTES];raw.read_exact_at(&mut backup,(sectors-1-TABLE_SECTORS)*SECTOR)?;
        if table!=backup||crc32(&table)!=u32le(&p,88)||crc32(&table)!=u32le(&b,88){return Err(unsupported());}
        let mut ranges=vec![];let mut root=None;
        for (i,e) in table.chunks_exact(128).enumerate(){if e[..16].iter().all(|x|*x==0){continue;}let first=u64le(e,32);let last=u64le(e,40);if first<34||last<first||last>sectors-34||ranges.iter().any(|&(a,z)|first<=z&&last>=a){return Err(unsupported());}ranges.push((first,last));
            if e[..16]==LINUX_FS {if root.is_some(){return Err(unsupported());}root=Some((i,first,last));}
        }
        let (root,start,end)=root.ok_or_else(unsupported)?;if ranges.iter().any(|&(a,z)|a!=start&&z>=start){return Err(unsupported());}
        let mbr=at::<512>(raw,0)?;if mbr[510..]!=[0x55,0xaa]||mbr[450]!=0xee||u32le(&mbr,454)!=1||mbr[462..510].iter().any(|b|*b!=0){return Err(unsupported());}
        Ok(Self{primary:p,backup:b,table,root,start,end,mbr})
    }
    fn partition_bytes(&self,gib:u32)->Result<u64>{let last=u64::from(gib).checked_mul(GIB).ok_or_else(unsupported)?/SECTOR-34;(last.checked_sub(self.start).ok_or_else(unsupported)?+1).checked_mul(SECTOR).ok_or_else(unsupported)}
    fn write(&mut self,raw:&File,gib:u32)->Result<()> {let bytes=u64::from(gib)*GIB;let sectors=bytes/SECTOR;let last=sectors-34;self.partition_bytes(gib)?;
        put64(&mut self.table,self.root*128+40,last);let crc=crc32(&self.table);
        put64(&mut self.primary,32,sectors-1);put64(&mut self.primary,48,last);put32(&mut self.primary,88,crc);put32(&mut self.primary,16,0);let pc=crc32(&self.primary[..92]);put32(&mut self.primary,16,pc);
        put64(&mut self.backup,24,sectors-1);put64(&mut self.backup,48,last);put64(&mut self.backup,72,sectors-1-TABLE_SECTORS);put32(&mut self.backup,88,crc);put32(&mut self.backup,16,0);let bc=crc32(&self.backup[..92]);put32(&mut self.backup,16,bc);
        put32(&mut self.mbr,458,(sectors-1).min(u32::MAX as u64) as u32);
        raw.set_len(bytes)?;raw.write_all_at(&self.mbr,0)?;raw.write_all_at(&self.primary,SECTOR)?;raw.write_all_at(&self.table,2*SECTOR)?;raw.write_all_at(&self.table,(sectors-1-TABLE_SECTORS)*SECTOR)?;raw.write_all_at(&self.backup,(sectors-1)*SECTOR)?;raw.sync_all()?;Ok(())
    }
}
#[derive(Clone,Copy)] struct FsStats{block:u64,bytes:u64,free:u64,used:u64}
fn fs_stats(file:&File)->Result<FsStats>{let h=at::<1024>(file,1024)?;if h[56..58]!=[0x53,0xef]{return Err(unsupported());}let shift=u32le(&h,24);if shift>6{return Err(unsupported());}let block=1024u64<<shift;let wide=u32le(&h,96)&0x80!=0;let field=|lo,hi|u64::from(u32le(&h,lo)) | if wide{u64::from(u32le(&h,hi))<<32}else{0};let total=field(4,0x150);let reserved=field(8,0x154);let free=field(12,0x158);if free>total||reserved>total{return Err(unsupported());}let bytes=total.checked_mul(block).ok_or_else(unsupported)?;if bytes>file.metadata()?.len(){return Err(unsupported());}Ok(FsStats{block,bytes,free:free.saturating_sub(reserved)*block,used:(total-free)*block})}
fn check(path:&Path,t:&Tools,write:bool)->Result<()> {command(path,t.fsck,&["-f",if write{"-p"}else{"-n"},"root.ext4"])}
fn resize_root(stage:&StageDir<'_>,t:&Tools,root:&File,bytes:u64)->Result<FsStats>{let stats=fs_stats(root)?;let blocks=bytes/stats.block;if blocks==0||bytes<stats.bytes{return Err(unsupported());}root.set_len(bytes)?;check(&stage.path,t,true)?;command(&stage.path,t.resize,&["root.ext4",&blocks.to_string()])?;check(&stage.path,t,false)?;let result=fs_stats(root)?;if result.bytes>bytes||bytes-result.bytes>=result.block{return Err(unsupported());}root.set_len(bytes)?;if bytes>result.bytes{root.write_all_at(&vec![0;(bytes-result.bytes) as usize],result.bytes)?;}root.sync_all()?;Ok(result)}
struct Prepared<'a>{stage:StageDir<'a>,layout:Layout,raw:File,root:File,tools:Tools,min_gib:u32,at_min:FsStats,current:FsStats,old_gib:u32}
impl Prepared<'_>{fn receipt(&self)->Value{json!({"minimum_gib":self.min_gib,"current_gib":self.old_gib,"used_bytes":self.current.used,"free_at_min_bytes":self.at_min.free,"current_free_bytes":self.current.free,"warning_below_bytes":WARNING,"headroom_bytes":HEADROOM})}}
fn prepare<'a>(state:&'a StateRoot,name:&str,old:&Geometry)->Result<Prepared<'a>>{
    if !available(){return Err(Error::Project("Для уменьшения нужны e2fsprogs и gptfdisk"));}let t=Tools::current()?;let vm=state.owner_vm_dir(name)?;let _hold=locked(&vm)?;
    let base=leaf(&vm,BASE,libc::O_RDONLY,true)?;let overlay=leaf(&vm,OVERLAY,libc::O_RDONLY,true)?;
    if !snapshot(&vm,&base,&overlay)?.same(old)||digest(&base)?!=release()?.1{return Err(stale());}
    room(&vm,u64::from(old.gib)*GIB*2+old.allocated)?;
    let stage=StageDir::new(state,name,old.dir)?;let cb=copied(&stage,&base,BASE)?;cb.set_permissions(fs::Permissions::from_mode(0o400))?;cb.sync_all()?;let co=copied(&stage,&overlay,"source.qcow2")?;if capacity(&co,true)?!=u64::from(old.gib)*GIB||digest(&cb)?!=release()?.1{return Err(stale());}
    command(&stage.path,tool()?,&["convert","-f","qcow2","-O","raw","source.qcow2","disk.raw"])?;
    let raw=stage.checked("disk.raw",libc::O_RDWR)?;if raw.metadata()?.len()!=u64::from(old.gib)*GIB{return Err(unsupported());}
    // Cloud-init may not have moved the secondary GPT yet; only the private
    // raw copy is normalized. Both GPT copies are checked before processing.
    command(&stage.path,t.gpt,&["-e","disk.raw"])?;let layout=Layout::read(&raw)?;
    let root=stage.fresh("root.ext4")?;let part=(layout.end-layout.start+1)*SECTOR;root.set_len(part)?;copy_region(&raw,&root,layout.start*SECTOR,0,part,true)?;root.sync_all()?;let current=fs_stats(&root)?;
    check(&stage.path,&t,false)?;check(&stage.path,&t,true)?;command(&stage.path,t.resize,&["-M","root.ext4"])?;check(&stage.path,&t,false)?;
    let min=fs_stats(&root)?;let base_min=(capacity(&base,false)?+GIB-1)/GIB;
    let required=layout.start*SECTOR+min.bytes+HEADROOM+34*SECTOR;
    let mut min_gib=((required+GIB-1)/GIB).max(base_min).max(3).min(u64::from(old.gib)) as u32;
    let mut at_min=current;
    while min_gib<old.gib {at_min=resize_root(&stage,&t,&root,layout.partition_bytes(min_gib)?)?;if at_min.free>=HEADROOM{break;}min_gib+=1;}
    if min_gib==old.gib{at_min=current;}
    Ok(Prepared{stage,layout,raw,root,tools:t,min_gib,at_min,current,old_gib:old.gib})
}
pub(crate) fn assess(state:&StateRoot,name:&str,old:&Geometry)->Result<Value>{Ok(prepare(state,name,old)?.receipt())}
#[derive(Serialize,Deserialize)]#[serde(deny_unknown_fields)]
struct Journal{stage:String,stage_id:Id,old:Geometry,new:Geometry,old_manifest:Vec<u8>,new_manifest:Vec<u8>}
fn swap(vm:&File,stage:&File)->Result<()> {
    #[cfg(target_os="macos")] {if unsafe{libc::renameatx_np(vm.as_raw_fd(),c"overlay.qcow2".as_ptr(),stage.as_raw_fd(),c"overlay.qcow2".as_ptr(),libc::RENAME_SWAP)}!=0{return Err(io::Error::last_os_error().into());} vm.sync_all()?;stage.sync_all()?;Ok(())}
    #[cfg(not(target_os="macos"))] {let _=(vm,stage);Err(unsupported())}
}
fn clear_pending(vm:&File)->Result<()> {let p=leaf(vm,PENDING,libc::O_RDONLY,true)?;still(vm,PENDING,&p)?;if unsafe{libc::unlinkat(vm.as_raw_fd(),c"disk-shrink.pending".as_ptr(),0)}!=0{return Err(io::Error::last_os_error().into());}vm.sync_all()?;Ok(())}
pub(crate) fn has_pending(vm:&File)->Result<bool>{match leaf(vm,PENDING,libc::O_RDONLY,true){Ok(_)=>Ok(true),Err(Error::Io(e)) if e.kind()==io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e)}}
/// Roll back the exact pending exchange. The recovery path never chooses a
/// different disk, guesses a manifest, or deletes the old image.
pub(crate) fn recover(state:&StateRoot,name:&str)->Result<()> {
    let vm=state.owner_vm_dir(name)?;if !has_pending(&vm)?{return Ok(());}let _hold=locked(&vm)?;
    let f=leaf(&vm,PENDING,libc::O_RDONLY,true)?;if f.metadata()?.len()>65536{return Err(stale());}
    let mut raw=vec![0;f.metadata()?.len() as usize];f.read_exact_at(&mut raw,0)?;let j:Journal=serde_json::from_slice(&raw).map_err(|_|stale())?;
    if !j.stage.starts_with("disk-shrink-")||j.stage.len()!=44||!j.stage[12..].bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))||id(&vm)?!=j.old.dir||j.old.dir!=j.new.dir{return Err(stale());}
    let leaf_name=CString::new(j.stage.as_bytes()).map_err(|_|stale())?;let fd=unsafe{libc::openat(vm.as_raw_fd(),leaf_name.as_ptr(),libc::O_RDONLY|libc::O_DIRECTORY|libc::O_NOFOLLOW|libc::O_CLOEXEC)};if fd<0{return Err(stale());}let stage=unsafe{File::from_raw_fd(fd)};dir(&stage,true)?;if id(&stage)?!=j.stage_id{return Err(stale());}
    let current=geometry(&vm)?;let staged=leaf(&stage,OVERLAY,libc::O_RDONLY,true)?;
    if current.same(&j.new)&&id(&staged)?==j.old.overlay {swap(&vm,&stage)?;}else if !current.same(&j.old)||id(&staged)?!=j.new.overlay{return Err(stale());}
    let raw_manifest=state.read(&format!("vms/{name}/image.json"))?.ok_or_else(stale)?;
    if raw_manifest==j.new_manifest{state.disk_commit(name,&j.old,Some(&raw_manifest),&j.old_manifest)?;}else if raw_manifest!=j.old_manifest{return Err(stale());}
    if !geometry(&vm)?.same(&j.old){return Err(stale());}clear_pending(&vm)?;state.owner_vm_disk_clean_stage(name,&j.stage,j.old.dir,&stage)?;Ok(())
}
pub(crate) fn apply(state:&StateRoot,name:&str,old:&Geometry,old_manifest:&[u8],new_manifest:&[u8],gib:u32)->Result<Value>{
    if gib>=old.gib{return Err(Error::Invalid);}let mut p=prepare(state,name,old)?;if gib<p.min_gib{return Err(Error::Project("Размер ниже проверенного безопасного минимума"));}
    let final_stats=resize_root(&p.stage,&p.tools,&p.root,p.layout.partition_bytes(gib)?)?;if final_stats.free<HEADROOM{return Err(Error::Project("После уменьшения осталось меньше 500 МБ"));}
    p.layout.write(&p.raw,gib)?;copy_region(&p.root,&p.raw,0,p.layout.start*SECTOR,p.layout.partition_bytes(gib)?,false)?;p.raw.sync_all()?;Layout::read(&p.raw)?;command(&p.stage.path,p.tools.gpt,&["-v","disk.raw"])?;
    command(&p.stage.path,tool()?,&["convert","-f","raw","-O","qcow2","-B","base.qcow2","-F","qcow2","disk.raw","overlay.qcow2"])?;
    command(&p.stage.path,tool()?,&["compare","-f","raw","-F","qcow2","disk.raw","overlay.qcow2"])?;
    let temp_overlay=p.stage.checked(OVERLAY,libc::O_RDONLY)?;if capacity(&temp_overlay,true)?!=u64::from(gib)*GIB{return Err(unsupported());}temp_overlay.sync_all()?;
    let vm=state.owner_vm_dir(name)?;let _hold=locked(&vm)?;let orig_base=leaf(&vm,BASE,libc::O_RDONLY,true)?;let orig_overlay=leaf(&vm,OVERLAY,libc::O_RDONLY,true)?;if !snapshot(&vm,&orig_base,&orig_overlay)?.same(old)||has_pending(&vm)?{return Err(stale());}
    if digest(&orig_overlay)?!=digest(&p.stage.checked("source.qcow2",libc::O_RDONLY)?)?{return Err(stale());}
    let new=Geometry{gib,allocated:orig_base.metadata()?.blocks().saturating_add(temp_overlay.metadata()?.blocks()).saturating_mul(512),dir:old.dir,base:old.base,overlay:id(&temp_overlay)?};
    // Remove heavy intermediate files before creating the durable journal.
    for file in ["source.qcow2","disk.raw","root.ext4"]{p.stage.remove(file)?;}
    let mut backup=p.stage.fresh("original-image.json")?;backup.write_all(old_manifest)?;backup.sync_all()?;
    if state.read(&format!("vms/{name}/image.json"))?.as_deref()!=Some(old_manifest){return Err(stale());}
    let journal=Journal{stage:p.stage.stage.clone(),stage_id:id(&p.stage.fd)?,old:old.clone(),new:new.clone(),old_manifest:old_manifest.to_vec(),new_manifest:new_manifest.to_vec()};
    let mut marked=leaf(&vm,PENDING,libc::O_WRONLY|libc::O_CREAT|libc::O_EXCL,true)?;let bytes=serde_json::to_vec(&journal).map_err(|_|Error::Invalid)?;p.stage.retain=true;marked.write_all(&bytes)?;marked.sync_all()?;vm.sync_all()?;p.stage.fd.sync_all()?;
    let result:Result<()>=(||{swap(&vm,&p.stage.fd)?;state.disk_commit(name,&new,Some(old_manifest),new_manifest)?;clear_pending(&vm)?;Ok(())})();
    drop(_hold);
    if let Err(e)=result {let _=recover(state,name);return Err(e);}
    // The exchanged original overlay remains in the private stage, with its
    // verified base and exact original manifest for owner recovery.
    p.stage.fd.sync_all()?;
    Ok(json!({"disk_gib":gib,"free_bytes":final_stats.free,"backup_retained":true}))
}
