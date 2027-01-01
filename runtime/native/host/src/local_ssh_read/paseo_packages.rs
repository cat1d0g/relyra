//! Explicit owner-only fixed package staging through pinned local SSH.
//! No provider, external guest networking, system services, arbitrary path,
//! or arbitrary shell parameters. The only stdin is a pre-reviewed layer FD.
use super::*;
use crate::release_bundle::paseo_pack::{Pack,LAYERS};
const STAGE: &str=include_str!("../../../../guest/paseo/stage-pack.sh");
const FAILED:Error=Error::Project("Paseo package staging not confirmed");
fn quote(s:&str)->String{format!("'{}'",s.replace('\'',"'\"'\"'"))}
fn guest(ssh:&CleanSsh, command:&str, input:Option<File>, timeout:Duration)->Result<()> {
    ssh.check()?;
    let mut runner=ReadRunner::default();
    let mut command=ssh.identity.fixed_command(command)?;
    let result=if let Some(f)=input{runner.run_package_file(&mut command,timeout,f)}else{runner.run(&mut command,timeout)};
    if !runner.ready_to_shutdown(){std::process::exit(1);}
    ssh.check()?;
    let reply=result?;
    if !reply.status.success()||reply.host_pin_rejected||reply.stdout!=b"RELYRA_PASEO_OK\n"{return Err(FAILED);}
    Ok(())
}
pub(super) fn stage(ssh:&CleanSsh,state:&Arc<StateRoot>)->Result<()> {
    if !ssh.identity.same_state(state){return Err(FAILED);}
    let pack=Pack::cached(state)?;
    let mut nonce=[0u8;16];getrandom::getrandom(&mut nonce).map_err(|_|Error::Invalid)?;
    let nonce=crate::hex(&nonce);
    // Only the guest user's ordinary private data directory is affected.
    // Refuse existing destination and symlinked path components. A missed
    // completion is not retried automatically; no cleanup outside this nonce.
    let prefix=format!(r#"set -eu
umask 077
export PATH=/usr/bin:/bin LC_ALL=C
test "$(uname -s)" = Linux
test "$(uname -m)" = aarch64
root="$HOME/.local/share/relyra"
dest="$root/paseo-0.22.4"
job="$root/.paseo-input-{nonce}"
safe_dir() {{
  test -d "$1"
  test ! -L "$1"
  test "$(stat -c %u -- "$1")" = "$(id -u)"
  mode="$(stat -c %a -- "$1")"
  test "$((0$mode & 0022))" -eq 0
}}
safe_home() {{
  safe_dir "$HOME"
  test "$(realpath -- "$HOME")" = "$HOME"
}}
safe_root() {{
  safe_home
  for p in "$HOME/.local" "$HOME/.local/share" "$root"; do safe_dir "$p"; done
  test "$(stat -c %a -- "$root")" = 700
}}
safe_job() {{
  safe_root
  safe_dir "$job"
  test "$(stat -c %a -- "$job")" = 700
}}
clean_inputs() {{
  safe_job
  for f in "$job/paseo-arm64.tar.gz" "$job/node-layer-arm64.tar.gz"; do
    if test -e "$f" || test -L "$f"; then
      test ! -L "$f"
      test -f "$f"
      test "$(stat -c %u -- "$f")" = "$(id -u)"
      rm -- "$f"
    fi
  done
  rmdir -- "$job"
}}
"#);
    let ok="printf 'RELYRA_PASEO_OK\\n'";
    let begin=format!(r#"{prefix}
safe_home
for p in "$HOME/.local" "$HOME/.local/share" "$root"; do
  test ! -L "$p"
  if test ! -e "$p"; then mkdir -m 700 -- "$p"; fi
  safe_dir "$p"
done
safe_root
test ! -e "$dest"
 test ! -L "$dest"
mkdir -m 700 -- "$job"
safe_job
{ok}
"#);
    guest(ssh,&begin,None,Duration::from_secs(8))?;
    let result=(||->Result<()>{
        for (i,l) in LAYERS.iter().enumerate(){
            pack.check()?;state.verify()?;
            let command=format!(r#"{prefix}
safe_job
set -C
cat > "$job/{file}"
test "$(stat -c %s -- "$job/{file}")" = {size}
printf '%s  %s\n' '{sha}' "$job/{file}" | sha256sum -c - >/dev/null
{ok}
"#,file=l.file,size=l.size,sha=l.sha);
            guest(ssh,&command,Some(pack.file(i)?),Duration::from_secs(45))?;
            pack.check()?;state.verify()?;
        }
        let final_command=format!(r#"{prefix}
safe_job
test ! -e "$dest"
 test ! -L "$dest"
/bin/sh -c {script} relyra-paseo-stage "$job" "$job/package" >/dev/null
safe_job
test ! -L "$job/package"
mv -T -n -- "$job/package" "$dest"
test ! -e "$job/package"
 test -x "$dest/usr/local/bin/node"
clean_inputs
{ok}
"#,script=quote(STAGE));
        guest(ssh,&final_command,None,Duration::from_secs(45))?;
        pack.check()?;state.verify()?;
        Ok(())
    })();
    if result.is_err(){
        // Cleanup only our private nonce path, after revalidating SSH pin.
        // Never remove or retry a final published destination.
        let cleanup=format!(r#"{prefix}
safe_job
clean_inputs
{ok}
"#);
        let _=guest(ssh,&cleanup,None,Duration::from_secs(8));
    }
    result
}
