use std::io::{self, Read, Write};

pub const DEFAULT_PORT: u16 = 29500;
pub const DISCOVERY_PORT: u16 = 29501;

const MAGIC: [u8; 2] = *b"TD";

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchAction {
    Down = 0,
    Move = 1,
    Up = 2,
    Cancel = 3,
}

impl TouchAction {
    fn from_u8(v: u8) -> io::Result<Self> {
        match v {
            0 => Ok(Self::Down),
            1 => Ok(Self::Move),
            2 => Ok(Self::Up),
            3 => Ok(Self::Cancel),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid touch action",
            )),
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualNavAction {
    Back = 0,
    Reload = 1,
    PlayPause = 2,
}

impl VirtualNavAction {
    pub fn from_u8(v: u8) -> io::Result<Self> {
        match v {
            0 => Ok(Self::Back),
            1 => Ok(Self::Reload),
            2 => Ok(Self::PlayPause),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid virtual navigation action",
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Packet {
    Handshake {
        width: u16,
        height: u16,
        refresh_hz: u8,
        dpi_percent: u16,
    },
    SetResolution {
        width: u16,
        height: u16,
        refresh_hz: u8,
    },
    SetDpiScale {
        scale_percent: u16,
    },
    Touch {
        pointer_id: u8,
        action: TouchAction,
        x_norm: f32,
        y_norm: f32,
    },
    VideoFrame {
        is_keyframe: bool,
        pts_ms: u32,
        payload: Vec<u8>,
    },
    Ping(u32),
    Pong(u32),
    SetTargetFps {
        fps: u8,
    },
    VirtualNav {
        action: VirtualNavAction,
    },
}

impl Packet {
    pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        let mut body = Vec::with_capacity(64);
        match self {
            Packet::Handshake {
                width,
                height,
                refresh_hz,
                dpi_percent,
            } => {
                body.push(0x01);
                body.extend_from_slice(&width.to_le_bytes());
                body.extend_from_slice(&height.to_le_bytes());
                body.push(*refresh_hz);
                body.extend_from_slice(&dpi_percent.to_le_bytes());
            }
            Packet::SetResolution {
                width,
                height,
                refresh_hz,
            } => {
                body.push(0x02);
                body.extend_from_slice(&width.to_le_bytes());
                body.extend_from_slice(&height.to_le_bytes());
                body.push(*refresh_hz);
            }
            Packet::SetDpiScale { scale_percent } => {
                body.push(0x03);
                body.extend_from_slice(&scale_percent.to_le_bytes());
            }
            Packet::Touch {
                pointer_id,
                action,
                x_norm,
                y_norm,
            } => {
                body.push(0x04);
                body.push(*pointer_id);
                body.push(*action as u8);
                body.extend_from_slice(&x_norm.to_le_bytes());
                body.extend_from_slice(&y_norm.to_le_bytes());
            }
            Packet::VideoFrame {
                is_keyframe,
                pts_ms,
                payload,
            } => {
                body.push(0x05);
                body.push(u8::from(*is_keyframe));
                body.extend_from_slice(&pts_ms.to_le_bytes());
                body.extend_from_slice(payload);
            }
            Packet::Ping(seq) => {
                body.push(0x06);
                body.extend_from_slice(&seq.to_le_bytes());
            }
            Packet::Pong(seq) => {
                body.push(0x07);
                body.extend_from_slice(&seq.to_le_bytes());
            }
            Packet::SetTargetFps { fps } => {
                body.push(0x08);
                body.push(*fps);
            }
            Packet::VirtualNav { action } => {
                body.push(0x09);
                body.push(*action as u8);
            }
        }

        let len = u32::try_from(body.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Packet payload too large"))?;
        w.write_all(&MAGIC)?;
        w.write_all(&len.to_le_bytes())?;
        w.write_all(&body)?;
        Ok(())
    }

    pub fn read_from<R: Read>(r: &mut R) -> io::Result<Self> {
        let mut header = [0u8; 6];
        r.read_exact(&mut header)?;
        if header[0..2] != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid packet header"));
        }
        let len = u32::from_le_bytes([header[2], header[3], header[4], header[5]]) as usize;
        if len == 0 || len > 8 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Packet length out of bounds",
            ));
        }
        let mut buf = vec![0u8; len];
        r.read_exact(&mut buf)?;

        match buf[0] {
            0x01 if buf.len() == 8 => Ok(Packet::Handshake {
                width: u16::from_le_bytes([buf[1], buf[2]]),
                height: u16::from_le_bytes([buf[3], buf[4]]),
                refresh_hz: buf[5],
                dpi_percent: u16::from_le_bytes([buf[6], buf[7]]),
            }),
            0x02 if buf.len() == 6 => Ok(Packet::SetResolution {
                width: u16::from_le_bytes([buf[1], buf[2]]),
                height: u16::from_le_bytes([buf[3], buf[4]]),
                refresh_hz: buf[5],
            }),
            0x03 if buf.len() == 3 => Ok(Packet::SetDpiScale {
                scale_percent: u16::from_le_bytes([buf[1], buf[2]]),
            }),
            0x04 if buf.len() == 11 => Ok(Packet::Touch {
                pointer_id: buf[1],
                action: TouchAction::from_u8(buf[2])?,
                x_norm: f32::from_le_bytes([buf[3], buf[4], buf[5], buf[6]]),
                y_norm: f32::from_le_bytes([buf[7], buf[8], buf[9], buf[10]]),
            }),
            0x05 if buf.len() >= 6 => Ok(Packet::VideoFrame {
                is_keyframe: buf[1] != 0,
                pts_ms: u32::from_le_bytes([buf[2], buf[3], buf[4], buf[5]]),
                payload: buf[6..].to_vec(),
            }),
            0x06 if buf.len() == 5 => {
                Ok(Packet::Ping(u32::from_le_bytes([buf[1], buf[2], buf[3], buf[4]])))
            }
            0x07 if buf.len() == 5 => {
                Ok(Packet::Pong(u32::from_le_bytes([buf[1], buf[2], buf[3], buf[4]])))
            }
            0x08 if buf.len() == 2 => Ok(Packet::SetTargetFps { fps: buf[1] }),
            0x09 if buf.len() == 2 => Ok(Packet::VirtualNav {
                action: VirtualNavAction::from_u8(buf[1])?,
            }),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unknown packet type",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrip_handshake_fps_and_virtual_nav() {
        let mut bytes = Vec::new();
        let pkt = Packet::Handshake {
            width: 1340,
            height: 800,
            refresh_hz: 60,
            dpi_percent: 150,
        };
        pkt.write_to(&mut bytes).unwrap();
        let decoded = Packet::read_from(&mut Cursor::new(bytes)).unwrap();
        assert_eq!(pkt, decoded);

        let mut fps_bytes = Vec::new();
        let fps_pkt = Packet::SetTargetFps { fps: 60 };
        fps_pkt.write_to(&mut fps_bytes).unwrap();
        assert_eq!(
            fps_pkt,
            Packet::read_from(&mut Cursor::new(fps_bytes)).unwrap()
        );

        for action in [
            VirtualNavAction::Back,
            VirtualNavAction::Reload,
            VirtualNavAction::PlayPause,
        ] {
            let mut nav_bytes = Vec::new();
            let nav_pkt = Packet::VirtualNav { action };
            nav_pkt.write_to(&mut nav_bytes).unwrap();
            assert_eq!(
                nav_pkt,
                Packet::read_from(&mut Cursor::new(nav_bytes)).unwrap()
            );
        }
    }
}
