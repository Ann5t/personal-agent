//! An original can change from ASCII to Chinese long after the first preview.
//! Pick one codec while sealing the upload and keep offsets in decoded UTF-8.
//! Neither validation nor a later search needs a second copy of the original.
use encoding_rs::{
    Decoder, DecoderResult, Encoding, GB18030, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252,
};
use std::io::{self, Write};

#[derive(Default)]
pub struct Probe {
    sample: Vec<u8>,
    codecs: Vec<Decoder>,
    started: bool,
    buffer: Vec<u8>,
}

fn wide(sample: &[u8]) -> Option<&'static Encoding> {
    if sample.len() < 8 {
        return None;
    }
    let mut zeros = [0usize; 2];
    for (i, b) in sample.iter().enumerate() {
        if *b == 0 {
            zeros[i % 2] += 1;
        }
    }
    if zeros[1] > sample.len() / 6 && zeros[0] == 0 {
        Some(UTF_16LE)
    } else if zeros[0] > sample.len() / 6 && zeros[1] == 0 {
        Some(UTF_16BE)
    } else {
        None
    }
}

impl Probe {
    fn consume(&mut self, data: &[u8], last: bool) {
        if !self.started {
            if !last && data.is_ascii() {
                return;
            }
            self.started = true;
            self.codecs = [UTF_8, GB18030]
                .map(|enc| enc.new_decoder_without_bom_handling())
                .into();
            self.buffer.resize(65536, 0);
        }
        self.codecs.retain_mut(|decoder| {
            let mut tail = data;
            loop {
                let (result, used, _) =
                    decoder.decode_to_utf8_without_replacement(tail, &mut self.buffer, last);
                match result {
                    DecoderResult::InputEmpty => return true,
                    DecoderResult::Malformed(..) => return false,
                    DecoderResult::OutputFull => tail = &tail[used..],
                }
            }
        });
    }
    pub fn finish(mut self) -> &'static str {
        if let Some((encoding, _)) = Encoding::for_bom(&self.sample) {
            return encoding.name();
        }
        if let Some(enc) = wide(&self.sample) {
            return enc.name();
        }
        if !self.started {
            return UTF_8.name();
        }
        self.consume(&[], true);
        self.codecs
            .first()
            .map_or(WINDOWS_1252, |d| d.encoding())
            .name()
    }
    pub fn detect(bytes: &[u8]) -> &'static str {
        let mut probe = Self::default();
        probe.feed(bytes);
        probe.finish()
    }
    pub fn feed(&mut self, data: &[u8]) {
        let n = (8192 - self.sample.len()).min(data.len());
        self.sample.extend_from_slice(&data[..n]);
        self.consume(data, false);
    }
}
impl Write for Probe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.feed(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct TextDecoder(Decoder);
impl TextDecoder {
    pub fn new(label: &str) -> Option<Self> {
        let e = Encoding::for_label(label.as_bytes())?;
        [UTF_8, GB18030, UTF_16LE, UTF_16BE, WINDOWS_1252]
            .contains(&e)
            .then(|| Self(e.new_decoder_with_bom_removal()))
    }

    pub fn append(&mut self, data: &[u8], last: bool, out: &mut String) -> Option<()> {
        out.reserve(
            self.0
                .max_utf8_buffer_length_without_replacement(data.len())?,
        );
        let (status, used) = self.0.decode_to_string_without_replacement(data, out, last);
        (matches!(status, DecoderResult::InputEmpty) && used == data.len()).then_some(())
    }
}

/// File previews may end inside one codepoint. Only the preview is adjusted.
/// Leave an unrecognized binary or incomplete file intact.
pub fn complete_prefix(data: &mut Vec<u8>, label: &str) {
    let Some(enc) = Encoding::for_label(label.as_bytes()) else {
        return;
    };
    if enc == UTF_8 {
        if let Err(e) = std::str::from_utf8(data)
            && e.error_len().is_none()
        {
            data.truncate(e.valid_up_to());
        }
    } else if enc != WINDOWS_1252 {
        for n in 0..=3.min(data.len()) {
            let len = data.len() - n;
            if enc
                .decode_without_bom_handling_and_without_replacement(&data[..len])
                .is_some()
            {
                data.truncate(len);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_non_ascii_and_split_boundaries() {
        for (encoding, original) in [
            (GB18030, "跨页🔬测量"),
            (UTF_8, "跨页🔬测量"),
            (WINDOWS_1252, "café £"),
        ] {
            let bytes = encoding.encode(original).0;
            for split in 1..=bytes.len() {
                let mut p = Probe::default();
                p.feed(&vec![b' '; 1024 * 1024]);
                p.feed(&bytes[..split]);
                p.feed(&bytes[split..]);
                let label = p.finish();
                assert_eq!(label, encoding.name());
                let mut d = TextDecoder::new(label).unwrap();
                let mut out = String::new();
                d.append(&bytes[..split], false, &mut out).unwrap();
                d.append(&bytes[split..], true, &mut out).unwrap();
                assert_eq!(out, original);
                let mut prefix = bytes[..split].to_vec();
                complete_prefix(&mut prefix, label);
                let s = encoding
                    .decode_without_bom_handling_and_without_replacement(&prefix)
                    .unwrap();
                assert!(original.starts_with(s.as_ref()));
            }
        }
    }
}
