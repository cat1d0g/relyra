//! The ordinary read surface is deliberately only three fixed queries.
//! No provider/Paseo binary, generic command, installation or traffic probe.
use super::*;
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ToolGroup {
    Tools,
    Extras,
}
impl ToolGroup {
    pub(crate) fn command(self) -> &'static str {
        match self {
            Self::Tools => {
                r#"for tool in git curl rg; do
    "$tool" --version >/dev/null 2>&1 || echo "$tool"
done
df -k --output=avail "$HOME" | tail -1"#
            }
            Self::Extras => {
                r#"for tool in jq fdfind tree unzip make; do
    command -v "$tool" >/dev/null 2>&1 || echo "$tool"
done
df -k --output=avail "$HOME" | tail -1"#
            }
        }
    }
    fn allowed(self) -> &'static [&'static str] {
        match self {
            Self::Tools => &["git", "curl", "rg"],
            Self::Extras => &["jq", "fdfind", "tree", "unzip", "make"],
        }
    }
    pub(crate) fn parse_reply(self, ok: bool, stdout: &[u8]) -> Result<Value> {
        let error =
            || Error::Project("Не удалось проверить инструменты и свободное место в Ubuntu");
        if !ok || stdout.len() > 64 * 1024 {
            return Err(error());
        }
        let text = std::str::from_utf8(stdout).map_err(|_| error())?;
        let mut lines = text.lines().collect::<Vec<_>>();
        let disk = lines.pop().ok_or_else(error)?.trim();
        if disk.is_empty()
            || !disk.bytes().all(|b| b.is_ascii_digit())
            || lines.iter().any(|name| !self.allowed().contains(name))
        {
            return Err(error());
        }
        let free = disk.parse::<u64>().map_err(|_| error())? / 1024;
        Ok(
            json!({"installed":lines.is_empty(),"version":if lines.is_empty(){"Установлены"}else{""},"missing":lines,"free_mib":free}),
        )
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::qmp_registry) enum Query {
    Uname,
    Tools(ToolGroup),
}
impl Query {
    pub(in crate::qmp_registry) fn parse(s: &str) -> Result<Self> {
        match s {
            "uname" => Ok(Self::Uname),
            "tools" => Ok(Self::Tools(ToolGroup::Tools)),
            "extras" => Ok(Self::Tools(ToolGroup::Extras)),
            _ => Err(Error::Invalid),
        }
    }
    pub(super) fn command(self) -> &'static str {
        match self {
            Self::Uname => "uname -s",
            Self::Tools(group) => group.command(),
        }
    }
    pub(super) fn result(self, reply: Reply) -> Result<Value> {
        match self {
            Self::Uname => Ok(json!(reply.linux())),
            Self::Tools(group) => group.parse_reply(
                reply.status.success() && !reply.host_pin_rejected,
                &reply.stdout,
            ),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_shape_and_sealed_queries() {
        assert_eq!(
            ToolGroup::Tools.parse_reply(true, b"rg\n 2049\n").unwrap(),
            json!({"installed":false,"version":"","missing":["rg"],"free_mib":2})
        );
        assert_eq!(
            ToolGroup::Extras.parse_reply(true, b" 4096\r\n").unwrap(),
            json!({"installed":true,"version":"Установлены","missing":[],"free_mib":4})
        );
        for (ok, out) in [
            (false, b"1024\n".as_slice()),
            (true, b"unknown\n1024\n"),
            (true, b"git\nno\n"),
            (true, b"\xff\n"),
            (true, b""),
            (true, b"18446744073709551616\n"),
        ] {
            assert!(ToolGroup::Tools.parse_reply(ok, out).is_err());
        }
        assert!(ToolGroup::Tools
            .parse_reply(true, &vec![0; 64 * 1024 + 1])
            .is_err());
        for text in [
            "codex",
            "paseo",
            "uname -a",
            "ssh",
            "/usr/bin/true",
            "",
            "tools\n",
        ] {
            assert!(Query::parse(text).is_err());
        }
        for query in [
            Query::Uname,
            Query::Tools(ToolGroup::Tools),
            Query::Tools(ToolGroup::Extras),
        ] {
            let c = query.command();
            assert!(
                !c.contains("sudo")
                    && !c.contains("install")
                    && !c.contains("--login")
                    && !c.contains("paseo")
            );
        }
    }
}
