//! Read audio properties and picture data without decoding or loading the
//! whole audio stream. FLAC also needs exact, metadata-free byte counts.
use crate::model::AudioInfo;
use lofty::{
    config::ParseOptions,
    file::{AudioFile, TaggedFile, TaggedFileExt},
    mp4::{Mp4Codec, Mp4File},
    mpeg::{Layer, MpegFile},
    tag::{Accessor, TagType},
    wavpack::WavPackFile,
};
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
};

#[derive(Default)]
pub(super) struct Stream {
    pub info: AudioInfo,
    pub samples: u64,
    pub flac_bytes: Option<u64>,
    pub title: Option<String>,
    pub number: Option<u32>,
    pub count: usize,
    pub picture: Option<Vec<u8>>,
    pub wrong_role: bool,
}

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn take_u32(bytes: &mut &[u8]) -> Option<[u8; 4]> {
    bytes.split_off(..4)?.try_into().ok()
}
fn field<'a>(bytes: &mut &'a [u8], little: bool) -> Option<&'a [u8]> {
    let size = take_u32(bytes)?;
    let len = if little {
        u32::from_le_bytes(size)
    } else {
        u32::from_be_bytes(size)
    };
    bytes.split_off(..len as usize)
}

fn comments(mut block: &[u8], stream: &mut Stream) -> Option<()> {
    field(&mut block, true)?;
    let count = u32::from_le_bytes(take_u32(&mut block)?);
    for _ in 0..count {
        let value = std::str::from_utf8(field(&mut block, true)?).ok()?;
        let (key, text) = value.split_once('=')?;
        let key = key.to_ascii_uppercase();
        match key.as_str() {
            "TITLE" => stream.title = Some(text.into()),
            "TRACKNUMBER" => stream.number = text.split('/').next()?.parse().ok(),
            _ => {}
        }
        stream.info.tags.push(key);
    }
    Some(())
}

fn picture(mut block: &[u8]) -> Option<(u32, &[u8])> {
    let kind = u32::from_be_bytes(take_u32(&mut block)?);
    field(&mut block, false)?; // MIME declaration is not proof of image type.
    field(&mut block, false)?;
    block = block.get(16..)?; // Dimensions, colour depth, palette size
    let data = field(&mut block, false)?;
    (block.is_empty() && !data.is_empty()).then_some((kind, data))
}

impl Stream {
    fn add_picture(&mut self, kind: u32, data: &[u8]) {
        self.count += 1;
        self.info.has_picture = true;
        // MP4 covr lacks a picture role. Do not manufacture a back-cover error.
        if !matches!(kind, 0 | 3) {
            self.wrong_role = true;
        }
        if self.picture.is_none() || kind == 3 {
            self.picture = Some(data.to_vec());
        }
    }
}

pub(super) fn flac(file: File) -> io::Result<Stream> {
    let length = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut head = [0; 8];
    reader.read_exact(&mut head)?;
    if &head[..4] != b"fLaC" || head[4] & 0x7f != 0 || head[5..] != [0, 0, 34] {
        return Err(invalid("FLAC 文件头或首个 STREAMINFO 块无效"));
    }
    let mut block = [0u8; 34];
    reader.read_exact(&mut block)?;
    let word = u64::from_be_bytes(block[10..18].try_into().unwrap());
    let mut stream = Stream {
        info: AudioInfo {
            sample_rate: word >> 44,
            channels: ((word >> 41) & 7) + 1,
            bits_per_sample: ((word >> 36) & 31) + 1,
            ..Default::default()
        },
        samples: word & 0xfffffffff,
        ..Default::default()
    };
    if stream.info.sample_rate == 0 || stream.info.bits_per_sample < 4 {
        return Err(invalid("STREAMINFO 采样率或位深无效"));
    }
    let mut last = head[4] & 0x80 != 0;
    let mut offset = 42u64;
    while !last {
        let mut header = [0u8; 4];
        reader.read_exact(&mut header)?;
        last = header[0] & 0x80 != 0;
        let kind = header[0] & 0x7f;
        let len = u32::from_be_bytes([0, header[1], header[2], header[3]]);
        offset += 4 + u64::from(len);
        if offset > length || matches!(kind, 0 | 127) {
            return Err(invalid("FLAC 元数据块长度或类型无效"));
        }
        if matches!(kind, 4 | 6) {
            let mut data = vec![0u8; len as usize];
            reader.read_exact(&mut data)?;
            if kind == 4 {
                comments(&data, &mut stream)
                    .ok_or_else(|| invalid("FLAC Vorbis Comment 结构无效"))?;
            } else {
                let (role, data) =
                    picture(&data).ok_or_else(|| invalid("FLAC PICTURE 块不完整"))?;
                stream.add_picture(role, data);
            }
        } else {
            reader.seek(SeekFrom::Current(i64::from(len)))?;
        }
    }
    if length <= offset {
        return Err(invalid("FLAC 元数据之后没有音频数据"));
    }
    let mut sync = [0; 2];
    reader.read_exact(&mut sync)?;
    if sync[0] != 0xff || !matches!(sync[1], 0xf8 | 0xf9) {
        return Err(invalid("FLAC 元数据之后找不到有效的音频帧同步字"));
    }
    stream.flac_bytes = Some(length - offset);
    Ok(stream)
}

pub(super) fn other(file: File, ext: &str) -> io::Result<Stream> {
    let mut reader = BufReader::new(file);
    let tagged: TaggedFile = if ext == "m4a" {
        let mp4 = Mp4File::read_from(&mut reader, ParseOptions::new()).map_err(invalid)?;
        if mp4.properties().codec() != &Mp4Codec::AAC {
            return Err(invalid("M4A 文件中未找到要求的 AAC 音轨"));
        }
        mp4.into()
    } else if ext == "wv" {
        let file = WavPackFile::read_from(&mut reader, ParseOptions::new()).map_err(invalid)?;
        if !file.properties().is_lossless() {
            return Err(invalid("WavPack 文件不是独立的无损音频流"));
        }
        file.into()
    } else {
        // ID3 is optional and also appears on other MPEG audio layers.
        let file = MpegFile::read_from(&mut reader, ParseOptions::new()).map_err(invalid)?;
        if file.properties().layer() != &Layer::Layer3 {
            return Err(invalid("扩展名为 MP3，但音频不是 MPEG Audio Layer 3"));
        }
        file.into()
    };
    let props = tagged.properties();
    let rate = u64::from(props.sample_rate().unwrap_or(0));
    let channels = u64::from(props.channels().unwrap_or(0));
    if rate == 0 || channels == 0 {
        return Err(invalid("音频流采样率或声道数无效"));
    }
    let mut stream = Stream {
        info: AudioInfo {
            sample_rate: rate,
            channels,
            bits_per_sample: u64::from(props.bit_depth().unwrap_or(0)),
            ..Default::default()
        },
        samples: (props.duration().as_secs_f64() * rate as f64).round() as u64,
        ..Default::default()
    };
    for tag in tagged.tags() {
        if let Some(title) = tag.title() {
            stream.title = Some(title.into_owned());
        }
        if let Some(track) = tag.track() {
            stream.number = Some(track);
        }
        for item in tag.items() {
            if let Some(key) = item.key().map_key(TagType::VorbisComments) {
                stream.info.tags.push(key.to_ascii_uppercase());
            }
        }
        for picture in tag.pictures() {
            stream.add_picture(picture.pic_type().as_u8().into(), picture.data());
        }
    }
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flac_comment_keys_are_extracted_safely() {
        let mut block = Vec::new();
        block.extend_from_slice(&3u32.to_le_bytes());
        block.extend_from_slice(b"ATI");
        block.extend_from_slice(&1u32.to_le_bytes());
        block.extend_from_slice(&10u32.to_le_bytes());
        block.extend_from_slice(b"TITLE=Test");
        let mut stream = Stream::default();
        comments(&block, &mut stream).unwrap();
        assert_eq!(stream.info.tags, ["TITLE"]);
        assert_eq!(stream.title.as_deref(), Some("Test"));
        assert!(comments(&block[..5], &mut stream).is_none());
        assert!(picture(&[0; 32]).is_none());
    }
}
