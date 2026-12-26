//! Small AMF0 command subset. Ignore unneeded properties rather than retaining
//! arbitrary status objects or printing platform messages containing credentials.
use crate::{Code, SplitPublish};
const BAD: Code = "RTMP_CONNECT_FAILED";

fn text(b: &mut Vec<u8>, value: &str) -> Result<(), Code> {
    let size = u16::try_from(value.len()).map_err(|_| "URL_INVALID")?;
    b.extend(size.to_be_bytes());
    b.extend(value.as_bytes());
    Ok(())
}

pub(super) fn number(b: &mut Vec<u8>, n: u32) {
    b.push(0);
    b.extend(f64::from(n).to_be_bytes());
}
pub(super) fn string(b: &mut Vec<u8>, s: &str) -> Result<(), Code> {
    b.push(2);
    text(b, s)
}
pub(super) fn command(name: &str, id: u32) -> Result<Vec<u8>, Code> {
    let mut b = Vec::new();
    string(&mut b, name)?;
    number(&mut b, id);
    if name != "connect" {
        b.push(5);
    }
    Ok(b)
}
pub(super) fn connect(p: &SplitPublish, auth: &str) -> Result<Vec<u8>, Code> {
    let mut b = command("connect", 1)?;
    b.push(3);
    for (key, val) in [
        ("app", format!("{}{auth}", p.app)),
        ("type", "nonprivate".into()),
        ("flashVer", "FMLE/3.0 (compatible; FMSc/1.0)".into()),
        ("swfUrl", p.tc_url.clone()),
        ("tcUrl", format!("{}{auth}", p.tc_url)),
    ] {
        text(&mut b, key)?;
        string(&mut b, &val)?;
    }
    b.extend([0, 0, 9]);
    Ok(b)
}

#[derive(Default)]
pub(super) struct Reply {
    pub name: String,
    pub transaction: f64,
    pub stream: Option<u32>,
    pub code: String,
    pub description: String,
    pub level: String,
}

struct Parser<'a>(&'a [u8]);
impl<'a> Parser<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Code> {
        let (a, b) = self.0.split_at_checked(n).ok_or(BAD)?;
        self.0 = b;
        Ok(a)
    }
    fn byte(&mut self) -> Result<u8, Code> {
        Ok(self.take(1)?[0])
    }
    fn string(&mut self) -> Result<&'a str, Code> {
        let size = u16::from_be_bytes(self.take(2)?.try_into().unwrap());
        std::str::from_utf8(self.take(size as usize)?).map_err(|_| BAD)
    }
    fn number(&mut self) -> Result<f64, Code> {
        Ok(f64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn value(&mut self, out: &mut Reply, depth: u8, key: &str) -> Result<(), Code> {
        if depth > 12 {
            return Err(BAD);
        }
        match self.byte()? {
            0 => {
                self.take(8)?;
            }
            1 => {
                self.take(1)?;
            }
            2 => {
                let s = self.string()?;
                if depth == 1 {
                    match key {
                        "level" => out.level = s.into(),
                        "code" => out.code = s.into(),
                        "description" => out.description = s.into(),
                        _ => (),
                    }
                }
            }
            kind @ (3 | 8) => {
                if kind == 8 {
                    self.take(4)?;
                }
                loop {
                    let name = self.string()?;
                    if name.is_empty() && self.0.first() == Some(&9) {
                        self.take(1)?;
                        break;
                    }
                    self.value(out, depth + 1, name)?;
                }
            }
            5 | 6 => (),
            7 => {
                self.take(2)?;
            }
            10 => {
                let count = u32::from_be_bytes(self.take(4)?.try_into().unwrap());
                for _ in 0..count {
                    self.value(out, depth + 1, "")?;
                }
            }
            11 => {
                self.take(10)?;
            }
            12 => {
                let len = u32::from_be_bytes(self.take(4)?.try_into().unwrap());
                self.take(len as usize)?;
            }
            _ => return Err(BAD),
        }
        Ok(())
    }
}

pub(super) fn reply(data: &[u8]) -> Result<Reply, Code> {
    let mut b = Parser(data);
    if b.byte()? != 2 {
        return Err(BAD);
    }
    let mut r = Reply {
        name: b.string()?.into(),
        ..Default::default()
    };
    if !matches!(
        r.name.as_str(),
        "onStatus" | "_result" | "_error" | "onFCPublish"
    ) {
        return Ok(r);
    }
    if b.0.is_empty() && r.name == "onFCPublish" {
        return Ok(r);
    }
    if b.byte()? != 0 {
        return Err(BAD);
    }
    r.transaction = b.number()?;
    let mut index = 0;
    while !b.0.is_empty() {
        if index == 1 && b.0[0] == 0 {
            b.take(1)?;
            let n = b.number()?;
            if n >= 1. && n <= u32::MAX as f64 && n.fract() == 0. {
                r.stream = Some(n as u32);
            }
        } else {
            b.value(&mut r, 0, "")?;
        }
        index += 1;
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncated_and_nested_commands_are_bounded() {
        let mut b = command("onStatus", 0).unwrap();
        b.push(3);
        text(&mut b, "code").unwrap();
        string(&mut b, "NetStream.Publish.Start").unwrap();
        b.extend([0, 0, 9]);
        assert_eq!(reply(&b).unwrap().code, "NetStream.Publish.Start");
        for i in 0..b.len() {
            assert!(reply(&b[..i]).is_err() || reply(&b[..i]).unwrap().code.is_empty());
        }
        let mut b = command("_error", 1).unwrap();
        for _ in 0..50 {
            b.extend([3, 0, 1, b'k']);
        }
        assert!(reply(&b).is_err());
    }
}
