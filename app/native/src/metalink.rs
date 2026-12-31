use quick_xml::{
    escape::resolve_predefined_entity,
    events::{BytesStart, Event},
    name::ResolveResult,
    NsReader, XmlVersion,
};
use std::{fs::File, io::Read, path::Path};
use url::Url;

const NAMESPACE: &[u8] = b"urn:ietf:params:xml:ns:metalink";
const MAX_BYTES: usize = 1 << 20;
const MAX_DEPTH: usize = 4;
const MAX_PIECES: usize = 8192;
const MAX_ELEMENTS: usize = MAX_PIECES + 128;
const MAX_MIRRORS: usize = 32;
const MAX_URL: usize = 4096;
const MAX_TEXT: usize = 16 << 10;

#[derive(Debug)]
pub(super) struct Manifest {
    pub name: String,
    pub mirrors: Vec<String>,
    pub sha256: String,
    pub size: Option<u64>,
}

pub(super) fn read(path: &Path) -> Result<Manifest, String> {
    let path_text = path.as_os_str().to_string_lossy();
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("meta4"))
        || !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(safe_basename)
        || (cfg!(windows) && (path_text.starts_with(r"\\") || path_text.starts_with("//")))
    {
        return Err("Choose a local .meta4 Metalink file.".into());
    }
    let file_error = |_| "Could not read the Metalink file.".to_owned();
    let info = path.metadata().map_err(file_error)?;
    if !info.is_file() {
        return Err("Choose a local .meta4 Metalink file.".into());
    }
    if info.len() > MAX_BYTES as u64 {
        return Err("The Metalink file exceeds 1 MiB.".into());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(file_error)?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(file_error)?;
    parse(&bytes)
}

#[derive(Clone, Copy)]
enum Element {
    Root,
    File,
    Pieces,
    Hash { sha256: bool },
    PieceHash,
    Mirror { priority: u32 },
    Size,
    Metadata,
}

impl Element {
    fn container(self) -> bool {
        matches!(self, Self::Root | Self::File | Self::Pieces)
    }

    fn max_text(self) -> usize {
        match self {
            Self::Mirror { .. } => MAX_URL,
            Self::Hash { .. } | Self::PieceHash => 256,
            Self::Size => 64,
            _ => MAX_TEXT,
        }
    }
}

struct Frame {
    element: Element,
    text: String,
}

#[derive(Default)]
struct Parser {
    frames: Vec<Frame>,
    elements: usize,
    pieces: usize,
    root: bool,
    name: Option<String>,
    size: Option<u64>,
    sha256: Option<String>,
    mirrors: Vec<(u32, String)>,
}

impl Parser {
    fn start(&mut self, tag: &BytesStart<'_>) -> Result<(), String> {
        self.elements += 1;
        if self.elements > MAX_ELEMENTS || self.frames.len() >= MAX_DEPTH {
            return Err("The Metalink document has too many or deeply nested elements.".into());
        }
        let parent = self.frames.last().map(|frame| frame.element);
        let element = match (parent, tag.local_name().as_ref()) {
            (None, b"metalink") if !self.root => {
                attrs(tag, [])?;
                self.root = true;
                Element::Root
            }
            (Some(Element::Root), b"file") if self.name.is_none() => {
                let [name] = attrs(tag, [b"name"])?;
                let name = name
                    .filter(|name| safe_basename(name))
                    .ok_or("The Metalink filename must be a safe Windows-compatible basename.")?;
                self.name = Some(name);
                Element::File
            }
            (Some(Element::Root), b"file") => {
                return Err("A Metalink can contain exactly one file.".into());
            }
            (Some(Element::File), b"size") => {
                attrs(tag, [])?;
                Element::Size
            }
            (Some(Element::File), b"hash") => {
                let [algorithm] = attrs(tag, [b"type"])?;
                let algorithm = algorithm
                    .filter(|algorithm| valid_algorithm(algorithm))
                    .ok_or("The Metalink hash has an invalid algorithm name.")?;
                Element::Hash {
                    sha256: algorithm.eq_ignore_ascii_case("sha-256"),
                }
            }
            (Some(Element::File), b"url") => {
                let [priority, _location] = attrs(tag, [b"priority", b"location"])?;
                let priority = match priority {
                    Some(priority) => priority
                        .parse::<u32>()
                        .ok()
                        .filter(|n| (1..=999_999).contains(n))
                        .ok_or("The Metalink mirror priority must be between 1 and 999999.")?,
                    None => 999_999,
                };
                Element::Mirror { priority }
            }
            (Some(Element::File), b"pieces") => {
                let [algorithm, length] = attrs(tag, [b"type", b"length"])?;
                if !algorithm.is_some_and(|algorithm| valid_algorithm(&algorithm))
                    || !length
                        .and_then(|length| length.parse::<u64>().ok())
                        .is_some_and(|length| length > 0)
                {
                    return Err(
                        "The Metalink piece hashes specify an invalid algorithm or length.".into(),
                    );
                }
                Element::Pieces
            }
            (Some(Element::Pieces), b"hash") => {
                attrs(tag, [])?;
                self.pieces += 1;
                if self.pieces > MAX_PIECES {
                    return Err("The Metalink has too many piece hashes.".into());
                }
                Element::PieceHash
            }
            (Some(Element::Root), b"origin") => {
                attrs(tag, [b"dynamic"])?;
                Element::Metadata
            }
            (Some(Element::Root), b"generator" | b"published" | b"updated")
            | (
                Some(Element::File),
                b"copyright" | b"description" | b"identity" | b"language" | b"logo" | b"os"
                | b"publisher" | b"version",
            ) => {
                attrs(tag, [b"xml:lang"])?;
                Element::Metadata
            }
            (Some(Element::File), b"signature") => {
                attrs(tag, [b"mediatype"])?;
                Element::Metadata
            }
            _ => return Err("This Metalink contains an unsupported element or structure.".into()),
        };
        self.frames.push(Frame {
            element,
            text: String::new(),
        });
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), String> {
        match self.frames.last_mut() {
            Some(frame) if !frame.element.container() => {
                if frame.text.len() + text.len() > frame.element.max_text() {
                    return Err("A field in the Metalink file is too long.".into());
                }
                frame.text.push_str(text);
                Ok(())
            }
            _ if text
                .bytes()
                .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n')) =>
            {
                Ok(())
            }
            _ => Err("The Metalink contains unexpected text.".into()),
        }
    }

    fn end(&mut self) -> Result<(), String> {
        let frame = self.frames.pop().ok_or("The Metalink XML is malformed.")?;
        let text = frame.text.trim();
        match frame.element {
            Element::Hash { sha256: true } => {
                if self.sha256.is_some() || text.len() != 64 || !is_hex(text) {
                    return Err(
                        "Provide exactly one valid whole-file SHA-256 in the Metalink.".into(),
                    );
                }
                self.sha256 = Some(text.to_ascii_lowercase());
            }
            Element::Hash { sha256: false } | Element::PieceHash if !is_hex(text) => {
                return Err("A Metalink hash contains invalid hexadecimal characters.".into());
            }
            Element::Size => {
                if self.size.is_some()
                    || text.is_empty()
                    || !text.bytes().all(|byte| byte.is_ascii_digit())
                {
                    return Err("Provide at most one valid file size in the Metalink.".into());
                }
                self.size = Some(
                    text.parse()
                        .map_err(|_| "The Metalink file size is too large.")?,
                );
            }
            Element::Mirror { priority } => {
                if self.mirrors.len() >= MAX_MIRRORS {
                    return Err("The Metalink lists too many mirrors.".into());
                }
                self.mirrors.push((priority, mirror(text)?));
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Manifest, String> {
        let name = self.name.ok_or("The Metalink must name one file.")?;
        let sha256 = self
            .sha256
            .ok_or("The Metalink must provide a whole-file SHA-256.")?;
        if self.mirrors.is_empty() {
            return Err("The Metalink must provide at least one HTTPS mirror.".into());
        }
        self.mirrors.sort_by_key(|(priority, _)| *priority);
        let mut mirrors = Vec::new();
        for (_, url) in self.mirrors {
            if !mirrors.contains(&url) {
                mirrors.push(url);
            }
        }
        Ok(Manifest {
            name,
            mirrors,
            sha256,
            size: self.size,
        })
    }
}

fn parse(bytes: &[u8]) -> Result<Manifest, String> {
    if bytes.len() > MAX_BYTES {
        return Err("The Metalink file exceeds 1 MiB.".into());
    }
    let malformed = |_| "The Metalink XML is malformed.".to_owned();
    let xml = std::str::from_utf8(bytes).map_err(|_| "The Metalink must use UTF-8.")?;
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    reader.config_mut().check_comments = true;
    let mut parser = Parser::default();
    let mut first = true;
    loop {
        let (namespace, event) = reader.read_resolved_event().map_err(malformed)?;
        match event {
            Event::Start(tag) => {
                if !matches!(namespace, ResolveResult::Bound(namespace) if namespace.as_ref() == NAMESPACE)
                {
                    return Err("The file must use the Metalink 4 XML namespace.".into());
                }
                parser.start(&tag)?;
            }
            Event::End(_) => parser.end()?,
            Event::Text(text) => parser.text(
                &text
                    .xml_content(XmlVersion::Explicit1_0)
                    .map_err(|_| "Invalid Metalink text.")?,
            )?,
            Event::CData(text) => parser.text(
                &text
                    .xml_content(XmlVersion::Explicit1_0)
                    .map_err(|_| "Invalid Metalink text.")?,
            )?,
            Event::GeneralRef(reference) => {
                if let Some(character) = reference.resolve_char_ref().map_err(malformed)? {
                    parser.text(character.encode_utf8(&mut [0u8; 4]))?;
                } else {
                    let name = reference.decode().map_err(|_| "Invalid Metalink entity.")?;
                    parser.text(
                        resolve_predefined_entity(&name)
                            .ok_or("Custom XML entities are unsupported.")?,
                    )?;
                }
            }
            Event::Decl(declaration) if first => {
                if declaration.version().map_err(malformed)?.as_ref() != b"1.0"
                    || declaration
                        .encoding()
                        .transpose()
                        .map_err(|_| "The Metalink XML declaration is malformed.")?
                        .is_some_and(|encoding| !encoding.eq_ignore_ascii_case(b"UTF-8"))
                {
                    return Err("The Metalink must use XML 1.0 and UTF-8.".into());
                }
            }
            Event::Comment(_) => {}
            Event::Eof if parser.frames.is_empty() => return parser.finish(),
            Event::DocType(_) | Event::PI(_) => {
                return Err(
                    "DOCTYPE declarations and XML processing instructions are unsupported.".into(),
                );
            }
            _ => return Err("The Metalink XML is malformed.".into()),
        }
        first = false;
    }
}

fn attrs<const N: usize>(
    tag: &BytesStart<'_>,
    names: [&[u8]; N],
) -> Result<[Option<String>; N], String> {
    let mut values = [const { None }; N];
    for attribute in tag.attributes() {
        let attribute = attribute
            .map_err(|_| "The Metalink contains an invalid or duplicate XML attribute.")?;
        let key = attribute.key.as_ref();
        if key == b"xmlns" || key.starts_with(b"xmlns:") {
            continue;
        }
        let index = names
            .iter()
            .position(|name| *name == key)
            .ok_or("The Metalink contains an unsupported XML attribute.")?;
        let value = attribute
            .decoded_and_normalized_value(XmlVersion::Explicit1_0, tag.decoder())
            .map_err(|_| "The Metalink contains an invalid XML attribute value.")?;
        if value.len() > MAX_URL {
            return Err("A Metalink XML attribute is too long.".into());
        }
        values[index] = Some(value.into_owned());
    }
    Ok(values)
}

fn safe_basename(name: &str) -> bool {
    let bare = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered_device = bare
        .strip_prefix("COM")
        .or_else(|| bare.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1"
                    | "2"
                    | "3"
                    | "4"
                    | "5"
                    | "6"
                    | "7"
                    | "8"
                    | "9"
                    | "\u{b9}"
                    | "\u{b2}"
                    | "\u{b3}"
            )
        });
    !name.is_empty() && name == name.trim() && !name.ends_with('.')
        && name.encode_utf16().count() <= 240
        && !matches!(bare.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !numbered_device
        && !name.chars().any(|c| {
            c.is_control() || "<>:\"/\\|?*".contains(c)
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn is_hex(text: &str) -> bool {
    !text.is_empty()
        && text.len().is_multiple_of(2)
        && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_algorithm(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn mirror(text: &str) -> Result<String, String> {
    let error =
        "Each Metalink mirror must be an absolute HTTPS URL without credentials or fragments.";
    text.get(..8)
        .filter(|prefix| prefix.eq_ignore_ascii_case("https://"))
        .and_then(|_| text.get(8..))
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .filter(|authority| !authority.is_empty() && !authority.contains('@'))
        .ok_or(error)?;
    if text.contains('\\') || text.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(error.into());
    }
    let url = Url::parse(text).map_err(|_| error)?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(error.into());
    }
    Ok(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA256: &str = "AABBCCDDEEFF00112233445566778899AABBCCDDEEFF00112233445566778899";

    fn document(name: &str, content: &str) -> String {
        format!(
            r#"<metalink xmlns="urn:ietf:params:xml:ns:metalink"><file name="{name}">{content}</file></metalink>"#
        )
    }

    fn valid_file(url: &str) -> String {
        format!(r#"<hash type="sha-256">{SHA256}</hash><url>{url}</url>"#)
    }

    #[test]
    fn reads_one_file_with_ranked_unique_mirrors_and_a_whole_file_hash() {
        let xml = document(
            "Résumé &amp; notes.iso",
            &format!(
                r#"<description>Sample</description><size>123</size>
                    <hash type="sha-1">{}</hash><hash type="sha-256">{SHA256}</hash>
                    <url priority="4">HTTPS://mirror.example.invalid/image?one=1&amp;two=2</url>
                    <url priority="3">https://first.example.invalid/image</url>
                    <url priority="5">https://first.example.invalid/image</url>
                    <url>https://other.example.invalid/image</url>
                    <pieces type="sha-256" length="64"><hash>{SHA256}</hash></pieces>"#,
                "00".repeat(20)
            ),
        );
        let xml = format!("\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>{xml}");
        let manifest = parse(xml.as_bytes()).unwrap();
        assert_eq!(manifest.name, "Résumé & notes.iso");
        assert_eq!(manifest.sha256, SHA256.to_ascii_lowercase());
        assert_eq!(manifest.size, Some(123));
        assert_eq!(
            manifest.mirrors,
            [
                "https://first.example.invalid/image",
                "https://mirror.example.invalid/image?one=1&two=2",
                "https://other.example.invalid/image",
            ]
        );
    }

    #[test]
    fn accepts_metalink_namespace_prefixes_but_rejects_extensions() {
        let xml = format!(
            r#"<m:metalink xmlns:m="urn:ietf:params:xml:ns:metalink">
                <m:file name="a.bin"><m:hash type="sha-256">{SHA256}</m:hash>
                <m:url><![CDATA[https://example.invalid/file?x=1&y=2]]></m:url></m:file>
                </m:metalink>"#
        );
        assert_eq!(parse(xml.as_bytes()).unwrap().size, None);
        let xml = xml.replace("<m:url>", r#"<m:url xmlns:m="urn:invalid:metalink">"#);
        assert!(parse(xml.as_bytes()).is_err());
    }

    #[test]
    fn rejects_doctypes_malformed_xml_multiple_files_and_missing_integrity() {
        let url = "<url>https://example.invalid/file</url>";
        let valid = document("data.bin", &valid_file("https://example.invalid/file"));
        let invalid = [
            format!(r#"<!DOCTYPE metalink SYSTEM "file:///external.dtd">{valid}"#),
            format!("<?xml-stylesheet href=\"https://example.invalid/style\"?>{valid}"),
            format!("{valid}{valid}"),
            valid.replace("</file>", "</size>"),
            valid.replace("</metalink>", ""),
            valid.replace("</metalink>", "<file name=\"other.bin\" /></metalink>"),
            valid.replace("<file ", "<file xml:base=\"https://example.invalid/\" "),
            valid.replace(
                "https://example.invalid/file",
                "https://example.invalid/file?q=&custom;",
            ),
            valid.replace(SHA256, "notenough"),
            valid.replace(
                "</file>",
                &format!(r#"<hash type="sha-256">{SHA256}</hash></file>"#),
            ),
            document("data.bin", url),
            document(
                "data.bin",
                &format!(
                    r#"<pieces type="sha-256" length="1"><hash>{SHA256}</hash></pieces>{url}"#
                ),
            ),
            document("data.bin", &valid_file("")),
        ];
        for xml in invalid {
            assert!(parse(xml.as_bytes()).is_err(), "accepted {xml}");
        }
    }

    #[test]
    fn rejects_unsafe_basenames_and_mirrors() {
        for name in [
            ".",
            "..",
            "../other.iso",
            "..\\other.iso",
            "C:\\disk.iso",
            "file.bin:stream",
            "CON.txt",
            "lpt².bin",
            "NUL .iso",
            "name. ",
            " t.iso",
            "file\u{202e}.iso",
        ] {
            assert!(
                parse(document(name, &valid_file("https://example.invalid/file")).as_bytes())
                    .is_err(),
                "{name}"
            );
        }
        for url in [
            "http://example.invalid/image",
            "https://user@example.invalid/image",
            "https://@example.invalid/image",
            "https:///example.invalid/image",
            "https://example.invalid/a#b",
            "https://example.invalid\\image",
            "https://example.invalid/a&#10;b",
            "file:///unsafe",
            "//example.invalid/image",
        ] {
            assert!(
                parse(document("data.bin", &valid_file(url)).as_bytes()).is_err(),
                "{url}"
            );
        }
    }

    #[test]
    fn enforces_independent_input_limits() {
        let valid_url = "https://example.invalid/image";
        let mirrors = format!("<url>{valid_url}</url>").repeat(MAX_MIRRORS);
        let xml = document("data.bin", &(valid_file(valid_url) + &mirrors));
        assert!(parse(xml.as_bytes()).is_err());
        let pieces = "<hash>AB</hash>".repeat(MAX_PIECES + 1);
        let pieces = format!(r#"<pieces type="sha-256" length="1">{pieces}</pieces>"#);
        let xml = document("data.bin", &(valid_file(valid_url) + &pieces));
        assert!(parse(xml.as_bytes()).is_err());
        assert!(parse(&vec![b' '; MAX_BYTES + 1]).is_err());
        let long_url = format!("{valid_url}{}", "x".repeat(MAX_URL));
        assert!(parse(document("data.bin", &valid_file(&long_url)).as_bytes()).is_err());
    }
}
