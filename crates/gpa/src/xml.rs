//! Zero-dependency iterative XML tag and attribute scanner for GTK Grappa (`.gpa`) documents.

#![forbid(unsafe_code)]

/// A parsed XML element open/self-closing tag with its attributes.
#[derive(Clone, Debug)]
pub(crate) struct XmlElement {
    pub(crate) tag: String,
    pub(crate) attrs: Vec<(String, String)>,
}

impl XmlElement {
    #[must_use]
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Scans an XML document and returns every element open/self-closing tag in document order,
/// skipping comments, processing instructions, CDATA, and `<metadata>...</metadata>` subtrees.
#[must_use]
pub(crate) fn scan_elements(input: &str) -> Vec<XmlElement> {
    let mut elements = Vec::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut inside_metadata = false;

    while i < len {
        let Some(rel) = input[i..].find('<') else {
            break;
        };
        i += rel + 1;
        if i >= len {
            break;
        }

        // Comment: <!-- ... -->
        if input[i..].starts_with("!--") {
            i += 3;
            if let Some(end) = input[i..].find("-->") {
                i += end + 3;
            } else {
                break;
            }
            continue;
        }

        // Processing instruction: <? ... ?>
        if bytes[i] == b'?' {
            if let Some(end) = input[i..].find("?>") {
                i += end + 2;
            } else {
                break;
            }
            continue;
        }

        // CDATA / DOCTYPE: <! ... >
        if bytes[i] == b'!' {
            if let Some(end) = input[i..].find('>') {
                i += end + 1;
            } else {
                break;
            }
            continue;
        }

        // Closing tag: </tag>
        if bytes[i] == b'/' {
            i += 1;
            let start = i;
            while i < len && bytes[i] != b'>' && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let close_tag = &input[start..i];
            if close_tag == "metadata" {
                inside_metadata = false;
            }
            if let Some(end) = input[i..].find('>') {
                i += end + 1;
            } else {
                break;
            }
            continue;
        }

        // Opening or self-closing tag
        let tag_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/' {
            i += 1;
        }
        let tag = input[tag_start..i].to_string();

        let mut attrs = Vec::new();
        let mut self_closing = false;

        loop {
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len {
                break;
            }
            if bytes[i] == b'>' {
                i += 1;
                break;
            }
            if bytes[i] == b'/' {
                self_closing = true;
                i += 1;
                if i < len && bytes[i] == b'>' {
                    i += 1;
                }
                break;
            }

            // Attribute name
            let name_start = i;
            while i < len
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'='
                && bytes[i] != b'>'
                && bytes[i] != b'/'
            {
                i += 1;
            }
            let attr_name = input[name_start..i].to_string();

            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len || bytes[i] != b'=' {
                continue;
            }
            i += 1; // skip '='
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len {
                break;
            }
            let quote = bytes[i];
            if quote == b'"' || quote == b'\'' {
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != quote {
                    i += 1;
                }
                let raw_val = &input[val_start..i];
                if i < len {
                    i += 1; // skip closing quote
                }
                if !attr_name.is_empty() {
                    attrs.push((attr_name, unescape_xml(raw_val)));
                }
            } else {
                // Unquoted fallback
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                let raw_val = &input[val_start..i];
                if !attr_name.is_empty() {
                    attrs.push((attr_name, unescape_xml(raw_val)));
                }
            }
        }

        if tag == "metadata" {
            if !self_closing {
                inside_metadata = true;
            }
            continue;
        }
        if inside_metadata {
            continue;
        }

        elements.push(XmlElement { tag, attrs });
    }

    elements
}

fn unescape_xml(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    raw.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
