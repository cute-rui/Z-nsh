//! The v2 sidecar uses RDF properties. The editable representation stays typed
//! so a sync merge can compare individual adjustment fields.
use crate::SidecarError;
use nx_contract::Error;
use serde_json::{Map, Value};
const NX: &str = "https://github.com/cute-rui/Z-nsh/ns/2/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const IPTC: &str = "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/";
const EXT: &str = "http://iptc.org/std/Iptc4xmpExt/2008-02-29/";
const PS: &str = "http://ns.adobe.com/photoshop/1.0/";
fn bad() -> SidecarError {
    SidecarError::Contract(Error::Shape)
}

pub fn sidecar_value(bytes: &[u8]) -> Result<Value, SidecarError> {
    if bytes.len() > 256 << 10 {
        return Err(SidecarError::TooLarge);
    }
    if bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'<') {
        return serde_json::from_slice(bytes).map_err(|_| SidecarError::Contract(Error::Json));
    }
    let xml = std::str::from_utf8(bytes).map_err(|_| bad())?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: 8192,
        ..Default::default()
    };
    let tree = roxmltree::Document::parse_with_options(xml, options).map_err(|_| bad())?;
    if tree
        .descendants()
        .any(|node| node.ancestors().nth(32).is_some())
    {
        return Err(bad());
    }
    let mut descriptions = tree
        .descendants()
        .filter(|n| n.has_tag_name((RDF, "Description")));
    let desc = descriptions.next().ok_or_else(bad)?;
    // Multiple RDF subjects cannot be flattened into a single edit without loss.
    if descriptions.next().is_some() {
        return Err(bad());
    }
    let mut out = Map::new();
    for attr in desc.attributes() {
        let k = match (attr.namespace(), attr.name()) {
            (Some(NX), key) => key,
            (Some(PS), "Headline") => "headline",
            (Some(IPTC), "Location") => "sublocation",
            (Some(PS), "City") => "city",
            (Some(PS), "State") => "province",
            (Some(PS), "Country") => "country",
            (Some(RDF), "about") if attr.value().is_empty() => continue,
            (ns, local) => {
                let expanded = format!("{{{}}}{local}", ns.unwrap_or_default());
                if out
                    .insert(expanded, Value::String(attr.value().into()))
                    .is_some()
                {
                    return Err(bad());
                }
                continue;
            }
        };
        if k == "extra" {
            let other: Map<String, Value> =
                serde_json::from_str(attr.value()).map_err(|_| bad())?;
            for (k, v) in other {
                if out.insert(k, v).is_some() {
                    return Err(bad());
                }
            }
            continue;
        }
        let value = match k {
            "schema" | "rating" | "label" | "adjust" | "protect" => {
                serde_json::from_str(attr.value()).map_err(|_| bad())?
            }
            _ => Value::String(attr.value().to_owned()),
        };
        if out.insert(k.into(), value).is_some() {
            return Err(bad());
        }
    }
    for node in desc.children().filter(|n| n.is_element()) {
        let (key, list) = match (node.tag_name().namespace(), node.tag_name().name()) {
            (Some(IPTC), "CreatorContactInfo") => {
                let mut fields = node.children().filter(|n| n.is_element());
                let email = fields.next().ok_or_else(bad)?;
                if fields.next().is_some()
                    || !email.has_tag_name((IPTC, "CiEmailWork"))
                    || email.children().any(|child| child.is_element())
                    || node.attributes().any(|a| {
                        a.namespace() != Some(RDF)
                            || a.name() != "parseType"
                            || a.value() != "Resource"
                    })
                    || out
                        .insert(
                            "contactEmail".into(),
                            Value::String(email.text().unwrap_or_default().into()),
                        )
                        .is_some()
                {
                    return Err(bad());
                }
                continue;
            }
            (Some(IPTC), "Scene") => ("sceneCodes", true),
            (Some(EXT), "Event") => ("event", false),
            (Some(DC), "title") => ("title", false),
            (Some(DC), "subject") => ("subject", true),
            (Some(DC), "rights") => ("rights", false),
            (Some(DC), "description") => ("caption", false),
            (Some(DC), "creator") => ("author", false),
            _ => return Err(bad()),
        };
        let mut items: Vec<_> = node
            .descendants()
            .filter(|n| n.has_tag_name((RDF, "li")))
            .map(|n| Value::String(n.text().unwrap_or_default().to_owned()))
            .collect();
        let value = if key == "sceneCodes" {
            let codes = items
                .iter()
                .map(|item| item.as_str().unwrap_or_default())
                .collect::<Vec<_>>();
            if codes.is_empty() || !codes.iter().all(|s| valid_scene(s)) {
                return Err(bad());
            }
            Value::String(codes.join(","))
        } else if list {
            Value::Array(items)
        } else if items.len() == 1 {
            items.remove(0)
        } else {
            return Err(bad());
        };
        if out.insert(key.into(), value).is_some() {
            return Err(bad());
        }
    }
    Ok(Value::Object(out))
}

fn valid_scene(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit())
}
fn xml_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
        .replace('\t', "&#9;")
}

pub fn sidecar_bytes(doc: &Value) -> Result<Vec<u8>, SidecarError> {
    crate::guard_document(doc)?;
    crate::decode_sidecar(doc.clone())?;
    match doc["schema"].as_u64() {
        Some(1) => return serde_json::to_vec(doc).map_err(|_| bad()),
        Some(2) => (),
        _ => return Err(SidecarError::Contract(Error::Schema)),
    }
    let mut properties = String::new();
    let mut elements = String::new();
    let mut extra = Map::new();
    let mut namespace_id = 0;
    for (k, v) in doc.as_object().ok_or_else(bad)? {
        let key = match k.as_str() {
            "schema" | "rating" | "label" | "editor" | "styleId" | "crop" | "adjust"
            | "protect" | "gps" | "captureTime" => format!("nx:{k}"),
            "headline" => "photoshop:Headline".into(),
            "sublocation" => "Iptc4xmpCore:Location".into(),
            "city" => "photoshop:City".into(),
            "province" => "photoshop:State".into(),
            "country" => "photoshop:Country".into(),
            "contactEmail" => {
                let email = escape(v.as_str().ok_or_else(bad)?);
                elements.push_str(&format!(r#"<Iptc4xmpCore:CreatorContactInfo rdf:parseType="Resource"><Iptc4xmpCore:CiEmailWork>{email}</Iptc4xmpCore:CiEmailWork></Iptc4xmpCore:CreatorContactInfo>"#));
                continue;
            }
            "sceneCodes" => {
                elements.push_str("<Iptc4xmpCore:Scene><rdf:Bag>");
                for code in v.as_str().ok_or_else(bad)?.split(',') {
                    if !valid_scene(code) {
                        return Err(bad());
                    }
                    elements.push_str(&format!("<rdf:li>{code}</rdf:li>"));
                }
                elements.push_str("</rdf:Bag></Iptc4xmpCore:Scene>");
                continue;
            }
            "event" | "title" | "subject" | "rights" | "caption" | "author" => {
                let lang = " xml:lang=\"x-default\"";
                let (tag, container, attr) = match k.as_str() {
                    "event" => ("Iptc4xmpExt:Event", "Alt", lang),
                    "title" => ("dc:title", "Alt", lang),
                    "subject" => ("dc:subject", "Bag", ""),
                    "author" => ("dc:creator", "Seq", ""),
                    "rights" => ("dc:rights", "Alt", lang),
                    _ => ("dc:description", "Alt", lang),
                };
                elements.push_str(&format!("<{tag}><rdf:{container}>"));
                for value in v
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(v))
                {
                    elements.push_str(&format!(
                        "<rdf:li{attr}>{}</rdf:li>",
                        escape(value.as_str().ok_or_else(bad)?)
                    ));
                }
                elements.push_str(&format!("</rdf:{container}></{tag}>"));
                continue;
            }
            _ if k.starts_with('{') && k.contains('}') => {
                let (uri, local) = k[1..].rsplit_once('}').ok_or_else(bad)?;
                // Never interpolate user-supplied markup as an XML name.
                if !xml_name(local) || local == "xmlns" {
                    return Err(bad());
                }
                match uri {
                    "" => local.to_owned(),
                    "http://www.w3.org/XML/1998/namespace" => format!("xml:{local}"),
                    RDF => format!("rdf:{local}"),
                    _ => {
                        namespace_id += 1;
                        properties.push_str(&format!(" xmlns:p{namespace_id}=\"{}\"", escape(uri)));
                        format!("p{namespace_id}:{local}")
                    }
                }
            }
            _ if xml_name(k) && k != "extra" => format!("nx:{k}"),
            _ => {
                extra.insert(k.clone(), v.clone());
                continue;
            }
        };
        let text = v
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string());
        properties.push_str(&format!(" {key}=\"{}\"", escape(&text)));
    }
    if !extra.is_empty() {
        properties.push_str(&format!(
            " nx:extra=\"{}\"",
            escape(&Value::Object(extra).to_string())
        ))
    }
    let xml = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description rdf:about="" xmlns:nx="{NX}" xmlns:dc="{DC}" xmlns:photoshop="{PS}" xmlns:Iptc4xmpCore="{IPTC}" xmlns:Iptc4xmpExt="{EXT}"{properties}>{elements}</rdf:Description></rdf:RDF></x:xmpmeta>"#
    );
    if sidecar_value(xml.as_bytes())? != *doc {
        return Err(bad());
    }
    Ok(xml.into_bytes())
}

#[test]
fn typed_label_and_rdf_fields_round_trip() {
    let mut doc = serde_json::json!({"schema":2,"editor":"Z/2","label":0,"caption":"A&B\n<sky>","subject":["旅","two"],"author":"A","rights":"cc","note":"extra","rating":5});
    let bytes = sidecar_bytes(&doc).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("nx:label=\"0\""));
    assert_eq!(sidecar_value(&bytes).unwrap(), doc);
    for invalid in [
        serde_json::json!("red"),
        serde_json::json!(-1),
        serde_json::json!(10),
    ] {
        doc["label"] = invalid;
        assert!(sidecar_bytes(&doc).is_err());
    }
}

#[test]
fn foreign_attributes_survive_editing_and_parser_limits_apply() {
    let raw = format!(
        r#"<r:Description xmlns:r="{RDF}" xmlns:n="{NX}" xmlns:v="urn:other" v:index="a&amp;b" n:vendor="abc" n:editor="Test" n:schema="2"/>"#
    );
    let mut doc = sidecar_value(raw.as_bytes()).unwrap();
    doc["rating"] = Value::from(4);
    let bytes = sidecar_bytes(&doc).unwrap();
    let xml = roxmltree::Document::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
    let subject = xml
        .descendants()
        .find(|n| n.has_tag_name((RDF, "Description")))
        .unwrap();
    assert_eq!(subject.attribute(("urn:other", "index")), Some("a&b"));
    assert_eq!(subject.attribute((NX, "vendor")), Some("abc"));
    let wrapped = |n| format!("{}{}{}", "<x>".repeat(n), raw, "</x>".repeat(n));
    assert!(sidecar_value(wrapped(30).as_bytes()).is_ok());
    assert!(sidecar_value(wrapped(31).as_bytes()).is_err());
    assert!(sidecar_value(format!("<!DOCTYPE x [<!ENTITY a 'x'>]>{raw}").as_bytes()).is_err());
    assert!(sidecar_value(format!("<x>{raw}{raw}</x>").as_bytes()).is_err());
}

#[cfg(test)]
fn agency_fixture() -> Value {
    serde_json::json!({"schema":2,"editor":"Z/2","title":"News & Sport","headline":"Final",
        "sublocation":"Bay 3","country":"Japan","city":"Tokyo","province":"Tokyo",
        "contactEmail":"desk@example.org","event":"Summer games","sceneCodes":"010100,010200"})
}

#[test]
fn extended_fields_stay_independent_after_a_round_trip() {
    let mut doc = agency_fixture();
    let bytes = sidecar_bytes(&doc).unwrap();
    assert_eq!(sidecar_value(&bytes).unwrap(), doc);
    doc["sceneCodes"] = serde_json::json!("short");
    assert!(sidecar_bytes(&doc).is_err());
    let unsupported = String::from_utf8(bytes).unwrap().replace(
        "</Iptc4xmpCore:CreatorContactInfo>",
        "<Iptc4xmpCore:CiTelWork>555</Iptc4xmpCore:CiTelWork></Iptc4xmpCore:CreatorContactInfo>",
    );
    assert!(sidecar_value(unsupported.as_bytes()).is_err());
}

#[test]
#[ignore = "requires the PR runner's ExifTool"]
fn read_iptc_with_exiftool() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("agency.xmp");
    std::fs::write(&path, sidecar_bytes(&agency_fixture()).unwrap()).unwrap();
    let result = std::process::Command::new("exiftool")
        .args(["-j", "-n", "-struct"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(result.status.success());
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    let x = &result[0];
    println!("{x}");
    assert_eq!(x["Title"], "News & Sport");
    assert_eq!(x["Headline"], "Final");
    assert_eq!(x["City"], "Tokyo");
    assert_eq!(x["Location"], "Bay 3");
    assert_eq!(x["Event"], "Summer games");
    assert_eq!(x["Scene"], serde_json::json!(["010100", "010200"]));
    assert_eq!(x["CreatorContactInfo"]["CiEmailWork"], "desk@example.org");
}
