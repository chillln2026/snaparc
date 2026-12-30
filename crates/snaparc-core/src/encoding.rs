use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{BIG5, EUC_KR, Encoding, GB18030, GBK, SHIFT_JIS, UTF_8, WINDOWS_1252};

/// User-selectable filename encoding override for legacy ZIP archives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EncodingOverride {
    #[default]
    Auto,
    Utf8,
    Gb18030,
    Big5,
    ShiftJis,
    EucKr,
    Windows1252,
}

impl EncodingOverride {
    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "utf8" | "utf-8" => Self::Utf8,
            "gbk" | "gb2312" | "gb18030" => Self::Gb18030,
            "big5" => Self::Big5,
            "shift_jis" | "shift-jis" | "sjis" => Self::ShiftJis,
            "euc-kr" | "euckr" | "cp949" => Self::EucKr,
            "cp1252" | "windows-1252" | "latin1" => Self::Windows1252,
            _ => Self::Auto,
        }
    }

    pub const fn as_config_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Utf8 => "utf-8",
            Self::Gb18030 => "gb18030",
            Self::Big5 => "big5",
            Self::ShiftJis => "shift_jis",
            Self::EucKr => "euc-kr",
            Self::Windows1252 => "windows-1252",
        }
    }

    pub fn to_encoding(self) -> Option<&'static Encoding> {
        match self {
            Self::Auto => None,
            Self::Utf8 => Some(UTF_8),
            Self::Gb18030 => Some(GB18030),
            Self::Big5 => Some(BIG5),
            Self::ShiftJis => Some(SHIFT_JIS),
            Self::EucKr => Some(EUC_KR),
            Self::Windows1252 => Some(WINDOWS_1252),
        }
    }
}

/// Whole-archive encoding detector for legacy non-UTF-8 ZIP entries.
///
/// Feeding all non-UTF-8 raw entry names from an archive into a single detector
/// avoids misclassifying short Chinese filenames (e.g. `"说明.txt"`) as Shift-JIS
/// or Windows-1252.
pub struct BatchNameDecoder {
    detected: &'static Encoding,
    override_mode: EncodingOverride,
}

impl BatchNameDecoder {
    /// Analyze raw filename samples `(raw_bytes, zip_utf8_flag)` and choose the best
    /// fallback encoding for legacy non-UTF-8 entries.
    pub fn detect<'a>(
        samples: impl IntoIterator<Item = (&'a [u8], bool)>,
        override_mode: EncodingOverride,
    ) -> Self {
        if let Some(enc) = override_mode.to_encoding() {
            return Self {
                detected: enc,
                override_mode,
            };
        }

        let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
        let mut fed_bytes = 0usize;
        let mut raw_concat = Vec::new();
        const MAX_SAMPLE_BYTES: usize = 64 * 1024;

        for (raw, is_utf8_flag) in samples {
            if is_utf8_flag || raw.is_ascii() || std::str::from_utf8(raw).is_ok() {
                continue;
            }
            if fed_bytes < MAX_SAMPLE_BYTES {
                detector.feed(raw, false);
                detector.feed(b"\n", false);
                if raw_concat.len() < 8192 {
                    raw_concat.extend_from_slice(raw);
                    raw_concat.push(b'\n');
                }
                fed_bytes += raw.len() + 1;
            } else {
                break;
            }
        }

        let detected = if fed_bytes == 0 {
            UTF_8
        } else {
            // `tld = Some(b"cn")` gently biases ambiguous 2-4 byte CJK sequences toward GB18030,
            // while still detecting genuine Shift-JIS / EUC-KR / Big5 / Windows-1252 accurately.
            let guess = detector.guess(Some(b"cn"), Utf8Detection::Allow);
            if guess == GBK || (guess == WINDOWS_1252 && looks_like_gb18030(&raw_concat)) {
                GB18030
            } else {
                guess
            }
        };

        Self {
            detected,
            override_mode,
        }
    }

    pub const fn detected_encoding(&self) -> &'static Encoding {
        self.detected
    }

    /// Decode a single raw filename entry into UTF-8.
    pub fn decode(&self, raw: &[u8], is_utf8_flag: bool) -> String {
        if raw.is_ascii() {
            return String::from_utf8_lossy(raw).into_owned();
        }
        if is_utf8_flag || self.override_mode == EncodingOverride::Utf8 {
            return String::from_utf8_lossy(raw).into_owned();
        }
        if self.override_mode == EncodingOverride::Auto
            && let Ok(valid_utf8) = std::str::from_utf8(raw)
        {
            return valid_utf8.to_string();
        }

        let (cow, _, had_errors) = self.detected.decode(raw);
        if had_errors && self.detected != GB18030 && self.override_mode == EncodingOverride::Auto {
            let (gb_cow, _, gb_errors) = GB18030.decode(raw);
            if !gb_errors {
                return gb_cow.into_owned();
            }
        }
        cow.into_owned()
    }
}

/// Heuristic check: if all non-ASCII bytes cleanly decode as GB18030 without replacement
/// characters and contain valid CJK Unified Ideographs, prefer GB18030 over Windows-1252
/// (which never reports decode errors for single bytes).
fn looks_like_gb18030(sample: &[u8]) -> bool {
    let (decoded, _, had_errors) = GB18030.decode(sample);
    if had_errors {
        return false;
    }
    let mut cjk_count = 0usize;
    let mut non_ascii = 0usize;
    for ch in decoded.chars() {
        if !ch.is_ascii() {
            non_ascii += 1;
            if ('\u{4E00}'..='\u{9FFF}').contains(&ch)
                || ('\u{3000}'..='\u{303F}').contains(&ch)
                || ('\u{FF00}'..='\u{FFEF}').contains(&ch)
            {
                cjk_count += 1;
            }
        }
    }
    non_ascii > 0 && cjk_count * 2 >= non_ascii
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_gbk_chinese_filenames() {
        let names = ["项目文档/说明.txt", "项目文档/测试数据/报告2026.xlsx"];
        let encoded: Vec<Vec<u8>> = names
            .iter()
            .map(|s| GB18030.encode(s).0.into_owned())
            .collect();

        let decoder = BatchNameDecoder::detect(
            encoded.iter().map(|b| (b.as_slice(), false)),
            EncodingOverride::Auto,
        );
        assert_eq!(decoder.detected_encoding(), GB18030);
        for (raw, expected) in encoded.iter().zip(names.iter()) {
            assert_eq!(decoder.decode(raw, false), *expected);
        }
    }

    #[test]
    fn preserves_utf8_without_flag() {
        let raw = "新建文件夹/简历.pdf".as_bytes();
        let decoder = BatchNameDecoder::detect([(raw, false)], EncodingOverride::Auto);
        assert_eq!(decoder.decode(raw, false), "新建文件夹/简历.pdf");
    }

    #[test]
    fn repairs_short_two_char_gbk_name() {
        let raw = GB18030.encode("说明.txt").0.into_owned();
        let decoder = BatchNameDecoder::detect([(raw.as_slice(), false)], EncodingOverride::Auto);
        assert_eq!(decoder.decode(&raw, false), "说明.txt");
    }
}
