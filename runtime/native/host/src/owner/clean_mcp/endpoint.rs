//! Narrow owner-selected local adapter for MCP Streamable HTTP JSON-RPC.
//! Unix socket only; no process launch, TCP, URL, credentials, sessions or
//! general SSE support. An already-running owner service must explicitly
//! implement this documented JSON-response subset. Not a generic MCP client.
use crate::{
    error::{Error, Result},
    mcp_json::Json,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::UnixStream,
    time::{timeout_at, Instant},
};
const VERSION: &str = "2025-03-26";
const MAX_HEADER: usize = 8192;
const MAX_MESSAGE: usize = 128 * 1024;
const UNAVAILABLE: Error = Error::Project("Локальный MCP endpoint недоступен");
const PROTOCOL: Error =
    Error::Project("Локальный MCP не соответствует проверяемому JSON-протоколу");
fn identity(m: &fs::Metadata) -> (u64, u64, u32, u32) {
    (m.dev(), m.ino(), m.uid(), m.mode())
}
fn owner() -> u32 {
    unsafe { libc::geteuid() }
}
struct Dir {
    path: PathBuf,
    fd: File,
    identity: (u64, u64, u32, u32),
}
impl Dir {
    fn pin(path: &Path) -> Result<Self> {
        if !path.is_absolute()
            || path == Path::new("/")
            || path.as_os_str().as_bytes().len() > 4096
            || path.canonicalize().ok().as_deref() != Some(path)
        {
            return Err(UNAVAILABLE);
        }
        let m = fs::symlink_metadata(path)?;
        if !m.is_dir() || m.uid() != owner() || m.mode() & 0o777 != 0o700 {
            return Err(UNAVAILABLE);
        }
        let fd = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let this = Self {
            path: path.to_owned(),
            fd,
            identity: identity(&m),
        };
        this.check()?;
        Ok(this)
    }
    fn check(&self) -> Result<()> {
        let m = fs::symlink_metadata(&self.path)?;
        if identity(&m) != self.identity
            || identity(&self.fd.metadata()?) != self.identity
            || self.path.canonicalize().ok().as_deref() != Some(self.path.as_path())
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}
pub(in crate::owner) struct Root(Arc<Dir>);
impl Root {
    pub(in crate::owner) fn open(path: &Path) -> Result<Self> {
        Ok(Self(Arc::new(Dir::pin(path)?)))
    }
    pub(in crate::owner) fn path(&self) -> &Path {
        &self.0.path
    }
    pub(super) fn endpoint(&self, id: &str) -> Result<Endpoint> {
        if !super::id(id) {
            return Err(UNAVAILABLE);
        }
        self.0.check()?;
        let dir = Dir::pin(&self.0.path.join(id))?;
        let socket = dir.path.join("mcp.sock");
        // The socket address must fit without truncation on macOS and Linux.
        let address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if socket.as_os_str().as_bytes().len() >= address.sun_path.len() {
            return Err(UNAVAILABLE);
        }

        let m = fs::symlink_metadata(&socket)?;
        if !m.file_type().is_socket()
            || m.uid() != owner()
            || m.mode() & 0o777 != 0o600
            || m.nlink() != 1
        {
            return Err(UNAVAILABLE);
        }
        let e = Endpoint {
            root: self.0.clone(),
            dir,
            socket,
            socket_id: identity(&m),
        };
        e.check()?;
        Ok(e)
    }
}
pub(super) struct Endpoint {
    root: Arc<Dir>,
    dir: Dir,
    socket: PathBuf,
    socket_id: (u64, u64, u32, u32),
}
impl Endpoint {
    fn check(&self) -> Result<()> {
        self.root.check()?;
        self.dir.check()?;
        let m = fs::symlink_metadata(&self.socket)?;
        if !m.file_type().is_socket()
            || identity(&m) != self.socket_id
            || m.nlink() != 1
            || self.socket.canonicalize().ok().as_deref() != Some(self.socket.as_path())
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
    pub(super) fn digest(&self) -> String {
        super::hash(
            format!(
                "lyra-local-mcp-v1:{:?}:{:?}:{:?}",
                self.root.identity, self.dir.identity, self.socket_id
            )
            .as_bytes(),
        )
    }
    async fn connect(&self) -> Result<UnixStream> {
        self.check()?;
        let stream = UnixStream::connect(&self.socket).await?;
        if stream.peer_cred()?.uid() != owner() {
            return Err(UNAVAILABLE);
        }
        self.check()?;
        Ok(stream)
    }
}
async fn write_all(stream: &UnixStream, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        stream.writable().await?;
        match stream.try_write(data) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
async fn read_more(stream: &UnixStream, buf: &mut Vec<u8>, max: usize) -> Result<()> {
    let mut chunk = [0; 8192];
    loop {
        stream.readable().await?;
        match stream.try_read(&mut chunk) {
            Ok(0) => return Err(PROTOCOL),
            Ok(n) => {
                if buf.len().saturating_add(n) > max {
                    return Err(PROTOCOL);
                }
                buf.extend_from_slice(&chunk[..n]);
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
    }
}
fn headers(raw: &[u8]) -> Result<(u16, usize)> {
    let s = std::str::from_utf8(raw).map_err(|_| PROTOCOL)?;
    if !s.is_ascii() {
        return Err(PROTOCOL);
    }
    let mut lines = s.split("\r\n");
    let first = lines.next().ok_or(PROTOCOL)?;
    let mut status = first.splitn(3, ' ');
    if status.next() != Some("HTTP/1.1") {
        return Err(PROTOCOL);
    }
    let code = status
        .next()
        .ok_or(PROTOCOL)?
        .parse::<u16>()
        .map_err(|_| PROTOCOL)?;
    let mut fields = BTreeMap::new();
    for line in lines {
        let (k, v) = line.split_once(':').ok_or(PROTOCOL)?;
        if k.is_empty()
            || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || v.bytes().any(|b| b < 32 && b != b'\t' || b == 127)
            || fields.len() >= 32
        {
            return Err(PROTOCOL);
        }
        if fields.insert(k.to_ascii_lowercase(), v.trim()).is_some() {
            return Err(PROTOCOL);
        }
    }
    for bad in [
        "transfer-encoding",
        "content-encoding",
        "location",
        "mcp-session-id",
        "www-authenticate",
        "set-cookie",
    ] {
        if fields.contains_key(bad) {
            return Err(PROTOCOL);
        }
    }
    let length = match fields.get("content-length") {
        Some(v) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => {
            v.parse::<usize>().map_err(|_| PROTOCOL)?
        }
        None if code == 202 => 0,
        _ => return Err(PROTOCOL),
    };
    if length > MAX_MESSAGE {
        return Err(PROTOCOL);
    }
    if code == 200 {
        let ty = fields
            .get("content-type")
            .ok_or(PROTOCOL)?
            .to_ascii_lowercase();
        if ty != "application/json" && ty != "application/json; charset=utf-8" {
            return Err(PROTOCOL);
        }
    }
    Ok((code, length))
}
async fn post(
    endpoint: &Endpoint,
    body: &[u8],
    notification: bool,
    deadline: Instant,
) -> Result<Vec<u8>> {
    timeout_at(deadline,async{
  if body.len()>MAX_MESSAGE{return Err(PROTOCOL);}
  let stream=endpoint.connect().await?;
  let header=format!("POST /mcp HTTP/1.1\r\nHost: localhost\r\nMCP-Protocol-Version: {VERSION}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",body.len());
  endpoint.check()?;
  write_all(&stream,header.as_bytes()).await?;write_all(&stream,body).await?;
  let mut buf=Vec::new();
  let end=loop{
   if let Some(i)=buf.windows(4).position(|w|w==b"\r\n\r\n"){if i>MAX_HEADER{return Err(PROTOCOL);}break i;}
   if buf.len()>MAX_HEADER{return Err(PROTOCOL);}
   read_more(&stream,&mut buf,MAX_HEADER+MAX_MESSAGE+4).await?;
  };
  let (code,len)=headers(&buf[..end])?;let start=end+4;
  if (notification&&(code!=202||len!=0))||(!notification&&code!=200){return Err(PROTOCOL);}
  while buf.len()<start+len{read_more(&stream,&mut buf,start+len).await?;}
  if buf.len()!=start+len{return Err(PROTOCOL);}
  endpoint.check()?;Ok(buf.split_off(start))
 }).await.map_err(|_|UNAVAILABLE)?
}
enum Reply {
    Result(Json),
    Error(Json),
}
fn rpc_reply(raw: &[u8], id: i64) -> Result<Reply> {
    let value = Json::parse(raw)?;
    let fields = value.as_object().ok_or(PROTOCOL)?;
    if fields.len() != 3
        || fields.get("jsonrpc") != Some(&Json::string("2.0"))
        || fields.get("id") != Some(&Json::integer(id))
    {
        return Err(PROTOCOL);
    }
    if let Some(result) = fields.get("result") {
        return Ok(Reply::Result(result.clone()));
    }
    if let Some(error) = fields.get("error") {
        let e = error.as_object().ok_or(PROTOCOL)?;
        if !matches!(e.get("code"), Some(Json::Int(_)))
            || e.get("message").and_then(Json::as_str).is_none()
            || e.keys()
                .any(|k| !matches!(k.as_str(), "code" | "message" | "data"))
        {
            return Err(PROTOCOL);
        }
        return Ok(Reply::Error(error.clone()));
    }
    Err(PROTOCOL)
}
fn request(id: i64, method: &str, params: Json) -> Result<Vec<u8>> {
    Json::object([
        ("jsonrpc", Json::string("2.0")),
        ("id", Json::integer(id)),
        ("method", Json::string(method)),
        ("params", params),
    ])
    .bounded(MAX_MESSAGE)
    .map_err(Into::into)
}
fn expected_tools(list: &Json, actual: &Json) -> Result<()> {
    let a = actual.as_object().ok_or(PROTOCOL)?;
    if a.len() != 1 {
        return Err(PROTOCOL);
    }
    let tools = a.get("tools").and_then(Json::as_array).ok_or(PROTOCOL)?;
    let declared = list.as_array().ok_or(PROTOCOL)?;
    if tools.len() != declared.len() {
        return Err(PROTOCOL);
    }
    let collect = |rows: &[Json]| -> Result<BTreeMap<String, Json>> {
        let mut m = BTreeMap::new();
        for t in rows {
            let o = t.as_object().ok_or(PROTOCOL)?;
            let name = o.get("name").and_then(Json::as_str).ok_or(PROTOCOL)?;
            if m.insert(name.to_owned(), t.clone()).is_some() {
                return Err(PROTOCOL);
            }
        }
        Ok(m)
    };
    if collect(declared)? != collect(tools)? {
        return Err(Error::Project(
            "Декларация MCP изменилась: вызов не отправлен",
        ));
    }
    Ok(())
}
fn result_shape(value: &Json) -> Result<bool> {
    let o = value.as_object().ok_or(PROTOCOL)?;
    if o.keys()
        .any(|k| !matches!(k.as_str(), "content" | "structuredContent" | "isError"))
    {
        return Err(PROTOCOL);
    }
    let content = o.get("content").and_then(Json::as_array).ok_or(PROTOCOL)?;
    for item in content {
        let r = item.as_object().ok_or(PROTOCOL)?;
        if r.len() != 2
            || r.get("type") != Some(&Json::string("text"))
            || r.get("text").and_then(Json::as_str).is_none()
        {
            return Err(PROTOCOL);
        }
    }
    if o.get("structuredContent")
        .is_some_and(|x| x.as_object().is_none())
    {
        return Err(PROTOCOL);
    }
    match o.get("isError") {
        None | Some(Json::Bool(false)) => Ok(false),
        Some(Json::Bool(true)) => Ok(true),
        _ => Err(PROTOCOL),
    }
}
pub(super) enum Outcome {
    Actual { error: bool, json: String },
    Unknown,
}
// All preparatory exchanges must complete before calling. Any uncertain
// failure after entering the call exchange is never retried, even when the
// server may have acted. The caller retains its serialized owner lock.
pub(super) fn run(
    endpoint: &Endpoint,
    tools: &Value,
    tool: &str,
    arguments: &Json,
    before_call: impl FnOnce() -> Result<()>,
) -> Result<Outcome> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async{
  let deadline=Instant::now()+Duration::from_secs(10);
  let init=request(1,"initialize",Json::from_value(&json!({"protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"Lyra local owner","version":"1"}}))?)?;
  let Reply::Result(result)=rpc_reply(&post(endpoint,&init,false,deadline).await?,1)? else{return Err(PROTOCOL);};
  let r=result.as_object().ok_or(PROTOCOL)?;
  if r.get("protocolVersion").and_then(Json::as_str)!=Some(VERSION)||r.get("capabilities").and_then(Json::as_object).and_then(|c|c.get("tools")).and_then(Json::as_object).is_none(){return Err(PROTOCOL);}
  post(endpoint,br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,true,deadline).await?;
  let list=request(2,"tools/list",Json::empty())?;
  let Reply::Result(actual)=rpc_reply(&post(endpoint,&list,false,deadline).await?,2)? else{return Err(PROTOCOL);};
  expected_tools(&Json::from_value(tools)?,&actual)?;
  before_call()?;endpoint.check()?;
  let invocation=request(3,"tools/call",Json::object([("name",Json::string(tool)),("arguments",arguments.clone())]))?;
  let outcome:Result<Outcome>=async{
   match rpc_reply(&post(endpoint,&invocation,false,deadline).await?,3)?{
    Reply::Result(value)=>Ok(Outcome::Actual{error:result_shape(&value)?,json:String::from_utf8(value.bounded(MAX_MESSAGE)?).map_err(|_|PROTOCOL)?}),
    Reply::Error(value)=>Ok(Outcome::Actual{error:true,json:String::from_utf8(value.bounded(MAX_MESSAGE)?).map_err(|_|PROTOCOL)?}),
   }
  }.await;
  Ok(outcome.unwrap_or(Outcome::Unknown))
 })
}
