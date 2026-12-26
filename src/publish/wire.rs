//! RTMP chunk framing. Publishing needs only bounded control and command
//! messages from the peer. Different chunk streams can be interleaved.
use crate::{net::Transport, Code};
use std::{collections::HashMap, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt, WriteHalf},
    sync::Mutex,
};
const BAD: Code = "RTMP_CONNECT_FAILED";
pub(super) const LOST: Code = "PUBLISH_INTERRUPTED";
pub(super) const CHUNK: usize = 4096;

#[derive(Clone)]
pub(super) struct Writer(pub Arc<Mutex<WriteHalf<Box<dyn Transport>>>>);
impl Writer {
    pub async fn send(&self, kind: u8, id: u32, time: u32, body: &[u8]) -> Result<(), Code> {
        if body.len() > 0xffffff || time >= 0xffffff || body.is_empty() {
            return Err(BAD);
        }
        let channel = match kind {
            1..=6 => 2,
            20 if id != 0 => 4,
            8 => 4,
            9 => 6,
            18 => 5,
            _ => 3,
        };
        let mut b = Vec::with_capacity(12 + body.len() + body.len() / CHUNK);
        b.push(channel);
        b.extend(&time.to_be_bytes()[1..]);
        b.extend(&(body.len() as u32).to_be_bytes()[1..]);
        b.push(kind);
        b.extend(id.to_le_bytes());
        for (i, chunk) in body.chunks(CHUNK).enumerate() {
            if i > 0 {
                b.push(0xc0 | channel)
            }
            b.extend(chunk);
        }
        let mut out = self.0.lock().await;
        out.write_all(&b).await.map_err(|_| LOST)?;
        // A rustls write may only have buffered ciphertext.
        out.flush().await.map_err(|_| LOST)
    }
}

#[derive(Default)]
struct PartialMessage {
    kind: u8,
    id: u32,
    len: usize,
    extended: bool,
    body: Vec<u8>,
}
pub(super) struct Message {
    pub kind: u8,
    pub id: u32,
    pub body: Vec<u8>,
}
#[derive(Default)]
pub(super) struct Decoder {
    channels: HashMap<u32, PartialMessage>,
    pub chunk: usize,
    pub received: u32,
}
pub(super) fn int24(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]])
}
impl Decoder {
    pub fn new() -> Self {
        Self {
            chunk: 128,
            ..Default::default()
        }
    }
    pub fn abort(&mut self, cs: u32) {
        self.channels.remove(&cs);
    }
    pub async fn read(
        &mut self,
        io: &mut (impl AsyncRead + Unpin),
    ) -> Result<Option<Message>, Code> {
        let first = io.read_u8().await.map_err(|_| LOST)?;
        let fmt = first >> 6;
        let cs = match first & 63 {
            0 => 64 + io.read_u8().await.map_err(|_| LOST)? as u32,
            1 => 64 + io.read_u16_le().await.map_err(|_| LOST)? as u32,
            id => id as u32,
        };
        if !self.channels.contains_key(&cs) && (fmt != 0 || self.channels.len() >= 32) {
            return Err(BAD);
        }
        let channel = self.channels.entry(cs).or_default();
        let mut header = [0u8; 11];
        let len = [11, 7, 3, 0][fmt as usize];
        if fmt != 3 {
            if !channel.body.is_empty() {
                return Err(BAD);
            }
            io.read_exact(&mut header[..len]).await.map_err(|_| LOST)?;
            channel.extended = int24(&header) == 0xffffff;
            if fmt <= 1 {
                channel.len = int24(&header[3..]) as usize;
                if channel.len > 65536 {
                    return Err(BAD);
                }
                channel.kind = header[6];
            }
            if fmt == 0 {
                channel.id = u32::from_le_bytes(header[7..].try_into().unwrap());
            }
        }
        if channel.extended {
            io.read_u32().await.map_err(|_| LOST)?;
        }
        let offset = channel.body.len();
        let size = (channel.len - offset).min(self.chunk);
        channel.body.resize(offset + size, 0);
        io.read_exact(&mut channel.body[offset..])
            .await
            .map_err(|_| LOST)?;
        let basic = if cs >= 320 {
            3
        } else if cs >= 64 {
            2
        } else {
            1
        };
        self.received = self
            .received
            .wrapping_add((basic + len + 4 * channel.extended as usize + size) as u32);
        Ok((channel.body.len() == channel.len).then(|| Message {
            kind: channel.kind,
            id: channel.id,
            body: std::mem::take(&mut channel.body),
        }))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn interleaved_headers() {
        let mut buf = &[
            3, 0, 0, 0, 0, 0, 3, 20, 1, 0, 0, 0, 1, 2, 2, 0, 0, 0, 0, 0, 1, 4, 0, 0, 0, 0, 6, 0xc3,
            3, 0x83, 0, 0, 4, 4, 5, 0xc3, 6,
        ][..];
        let mut d = Decoder {
            chunk: 2,
            ..Default::default()
        };
        assert!(d.read(&mut buf).await.unwrap().is_none());
        assert_eq!(d.read(&mut buf).await.unwrap().unwrap().kind, 4);
        assert_eq!(d.read(&mut buf).await.unwrap().unwrap().body, [1, 2, 3]);
        assert!(d.read(&mut buf).await.unwrap().is_none());
        assert_eq!(d.read(&mut buf).await.unwrap().unwrap().body, [4, 5, 6]);
    }
}
