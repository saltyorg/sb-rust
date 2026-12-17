//! rTorrent's XML-RPC (<https://xmlrpc.com/spec.md>): a `methodCall` written
//! and a `methodResponse` read with quick-xml (motd spec, Tech Stack;
//! decision 10), in place of sb-go's go-rtorrent; motd's three data
//! calls go as one `system.multicall`. Only what rTorrent's answers to
//! motd's calls hold is read: `int`, `i4`, `i8`,
//! `string` (and an untyped value, a string by the spec), `array`, and a
//! `fault`'s `struct`; any other type is an error, where go-rtorrent's
//! type assertions panicked (Difference 13).
//!
//! Library-backed: quick-xml's `Writer` escapes the text it writes
//! (<https://docs.rs/quick-xml/0.42.0/quick_xml/writer/struct.Writer.html>),
//! and its `Reader` yields the events
//! (<https://docs.rs/quick-xml/0.42.0/quick_xml/reader/struct.Reader.html>),
//! references resolved with its `resolve_xml_entity` and
//! `BytesRef::resolve_char_ref`, an empty element expanded to its start
//! and end by the reader's `expand_empty_elements`. Why not serde through
//! quick-xml's `serialize` feature: its deserializer trims text that
//! stands alone (quick-xml 0.42.0 `src/de/mod.rs`), and XML-RPC's strings
//! keep their spaces; nor can the reader's `trim_text` stand in for the
//! blank-text rule here, since a reference (`&amp;`) is an event of its
//! own and trimming would eat the spaces beside it. Why not dxr or
//! another XML-RPC crate: map
//! policy 3 (thin clients); none is in the tree.

use std::borrow::Cow;

use quick_xml::Writer;
use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::reader::Reader;

/// How deep an answer may nest values: rTorrent's deepest is a list of
/// lists; a deeper one is refused rather than walked.
const MAX_DEPTH: usize = 16;

/// One XML-RPC value, as far as motd reads them.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Str(String),
    Array(Vec<Value>),
    Struct(Vec<(String, Value)>),
}

impl Value {
    /// The value as an integer, if it is one.
    #[must_use]
    pub fn int(&self) -> Option<i64> {
        match self {
            Value::Int(number) => Some(*number),
            _ => None,
        }
    }

    /// The value as a string, if it is one.
    #[must_use]
    pub fn str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }
}

/// Why an answer gave no values.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// rTorrent's own fault.
    #[error("fault {code}: {message}")]
    Fault { code: i64, message: String },
    /// Not an XML-RPC answer motd can read.
    #[error("unexpected answer: {0}")]
    Unexpected(String),
}

/// A `methodCall` of `method` with `params`, each a string.
///
/// # Errors
///
/// Only an I/O error of the writer, which writes to memory.
pub fn method_call(method: &str, params: &[&str]) -> std::io::Result<Vec<u8>> {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::Decl(BytesDecl::new("1.0", None, None)))?;
    writer
        .create_element("methodCall")
        .write_inner_content(|writer| {
            writer
                .create_element("methodName")
                .write_text_content(BytesText::new(method))?;
            writer
                .create_element("params")
                .write_inner_content(|writer| {
                    for param in params {
                        writer
                            .create_element("param")
                            .write_inner_content(|writer| {
                                writer
                                    .create_element("value")
                                    .write_inner_content(|writer| {
                                        writer
                                            .create_element("string")
                                            .write_text_content(BytesText::new(param))?;
                                        Ok(())
                                    })?;
                                Ok(())
                            })?;
                    }
                    Ok(())
                })?;
            Ok(())
        })?;
    Ok(writer.into_inner())
}

/// A `system.multicall` of `calls`, each a method and its parameters
/// (strings): one request whose answer holds each call's own, as
/// [`multicall_results`] reads it. The multicall convention
/// (<https://mirrors.talideon.com/articles/multicall.html>): one
/// parameter, an array of structs with `methodName` and `params`;
/// rTorrent serves it (xmlrpc-c's built-in method), and ruTorrent sends
/// its calls so.
///
/// # Errors
///
/// Only an I/O error of the writer, which writes to memory.
pub fn multicall(calls: &[(&str, &[&str])]) -> std::io::Result<Vec<u8>> {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::Decl(BytesDecl::new("1.0", None, None)))?;
    writer
        .create_element("methodCall")
        .write_inner_content(|writer| {
            writer
                .create_element("methodName")
                .write_text_content(BytesText::new("system.multicall"))?;
            writer
                .create_element("params")
                .write_inner_content(|writer| {
                    writer
                        .create_element("param")
                        .write_inner_content(|writer| {
                            array(writer, |writer| {
                                for (method, params) in calls {
                                    writer.create_element("value").write_inner_content(
                                        |writer| {
                                            writer.create_element("struct").write_inner_content(
                                                |writer| {
                                                    member(writer, "methodName", |writer| {
                                                        string(writer, method)
                                                    })?;
                                                    member(writer, "params", |writer| {
                                                        array(writer, |writer| {
                                                            for param in *params {
                                                                string(writer, param)?;
                                                            }
                                                            Ok(())
                                                        })
                                                    })
                                                },
                                            )?;
                                            Ok(())
                                        },
                                    )?;
                                }
                                Ok(())
                            })
                        })?;
                    Ok(())
                })?;
            Ok(())
        })?;
    Ok(writer.into_inner())
}

/// The writer's result for one element's content.
type Written = std::io::Result<()>;

/// `<value><string>text</string></value>`.
fn string(writer: &mut Writer<Vec<u8>>, text: &str) -> Written {
    writer
        .create_element("value")
        .write_inner_content(|writer| {
            writer
                .create_element("string")
                .write_text_content(BytesText::new(text))?;
            Ok(())
        })?;
    Ok(())
}

/// `<value><array><data>…</data></array></value>`, `items` writing the
/// values inside.
fn array(
    writer: &mut Writer<Vec<u8>>,
    items: impl FnOnce(&mut Writer<Vec<u8>>) -> Written,
) -> Written {
    writer
        .create_element("value")
        .write_inner_content(|writer| {
            writer
                .create_element("array")
                .write_inner_content(|writer| {
                    writer.create_element("data").write_inner_content(items)?;
                    Ok(())
                })?;
            Ok(())
        })?;
    Ok(())
}

/// A struct's `<member>`: its name, then `value` writing its value.
fn member(
    writer: &mut Writer<Vec<u8>>,
    name: &str,
    value: impl FnOnce(&mut Writer<Vec<u8>>) -> Written,
) -> Written {
    writer
        .create_element("member")
        .write_inner_content(|writer| {
            writer
                .create_element("name")
                .write_text_content(BytesText::new(name))?;
            value(writer)
        })?;
    Ok(())
}

/// Each call's answer in a `system.multicall`'s one value: an array with
/// an entry per call, in the calls' order, each an array of its values,
/// or that call's fault struct.
///
/// # Errors
///
/// [`Error::Unexpected`] when the value isn't such an array; an entry
/// that is neither is that call's [`Error::Unexpected`].
pub fn multicall_results(value: Value) -> Result<Vec<Result<Vec<Value>, Error>>, Error> {
    let Value::Array(entries) = value else {
        return Err(Error::Unexpected(
            "a multicall answer that isn't an array".to_string(),
        ));
    };
    Ok(entries
        .into_iter()
        .map(|entry| match entry {
            Value::Array(values) => Ok(values),
            fault @ Value::Struct(_) => Err(fault_of(&fault)),
            _ => Err(Error::Unexpected(
                "a multicall entry that isn't an array or a fault".to_string(),
            )),
        })
        .collect())
}

/// A `methodResponse`'s parameters, or its fault.
///
/// # Errors
///
/// [`Error::Fault`] for a fault, [`Error::Unexpected`] for anything that
/// isn't an answer of the types above.
pub fn response(body: &str) -> Result<Vec<Value>, Error> {
    let mut walk = Walk {
        reader: Reader::from_str(body),
        pending: None,
    };
    walk.reader.config_mut().expand_empty_elements = true;
    walk.open("methodResponse")?;
    let root = walk.next_start()?;
    match root.local_name().as_ref() {
        "params" => {
            let mut params = Vec::new();
            loop {
                match walk.significant()? {
                    Tag::Start(start) if start.local_name().as_ref() == "param" => {
                        walk.open("value")?;
                        params.push(walk.value(0)?);
                        walk.close("param")?;
                    }
                    Tag::End(end) if end.local_name().as_ref() == "params" => break,
                    other => return Err(unexpected(&other)),
                }
            }
            walk.close("methodResponse")?;
            Ok(params)
        }
        "fault" => {
            walk.open("value")?;
            let fault = walk.value(0)?;
            Err(fault_of(&fault))
        }
        other => Err(Error::Unexpected(format!("<{other}> in the answer"))),
    }
}

/// A fault's code and message, from its struct.
fn fault_of(fault: &Value) -> Error {
    let Value::Struct(members) = fault else {
        return Error::Unexpected("a fault that isn't a struct".to_string());
    };
    let member = |name: &str| members.iter().find(|(key, _)| key == name).map(|(_, v)| v);
    match (
        member("faultCode").and_then(Value::int),
        member("faultString").and_then(Value::str),
    ) {
        (Some(code), Some(message)) => Error::Fault {
            code,
            message: message.to_string(),
        },
        _ => Error::Unexpected("a fault without its code and string".to_string()),
    }
}

/// An element boundary or a run of text in the answer, borrowing directly
/// from the response body where possible to avoid per-tag heap allocations.
#[derive(Debug, PartialEq)]
enum Tag<'a> {
    Start(BytesStart<'a>),
    End(BytesEnd<'a>),
    Text(Cow<'a, str>),
}

fn unexpected(tag: &Tag<'_>) -> Error {
    Error::Unexpected(match tag {
        Tag::Start(start) => format!("<{}>", start.local_name().as_ref()),
        Tag::End(end) => format!("</{}>", end.local_name().as_ref()),
        Tag::Text(_) => "text out of place".to_string(),
    })
}

/// Whether `tag` is text of spaces and line ends only, which XML-RPC's
/// layout may put between elements.
fn blank(tag: &Tag<'_>) -> bool {
    matches!(tag, Tag::Text(text) if text.trim().is_empty())
}

/// Appends `piece` to an optional `Cow`, borrowing directly when it is the
/// first piece and allocating only when multiple pieces or entities join.
fn push_text<'a>(slot: &mut Option<Cow<'a, str>>, piece: Cow<'a, str>) {
    match slot {
        None => *slot = Some(piece),
        Some(existing) => existing.to_mut().push_str(&piece),
    }
}

/// The reader, walked tag by tag, with at most one tag read ahead.
struct Walk<'a> {
    reader: Reader<&'a [u8]>,
    pending: Option<Tag<'a>>,
}

impl<'a> Walk<'a> {
    /// The next tag: a run of text and references joined into one text,
    /// comments and the declaration passed over.
    fn next_tag(&mut self) -> Result<Tag<'a>, Error> {
        if let Some(tag) = self.pending.take() {
            return Ok(tag);
        }
        let mut text: Option<Cow<'a, str>> = None;
        loop {
            let event = self
                .reader
                .read_event()
                .map_err(|err| Error::Unexpected(format!("not XML: {err}")))?;
            let tag = match event {
                Event::Text(t) => {
                    push_text(&mut text, t.xml10_content());
                    continue;
                }
                Event::CData(t) => {
                    push_text(&mut text, t.xml10_content());
                    continue;
                }
                Event::GeneralRef(r) => {
                    match r.resolve_char_ref() {
                        Ok(Some(c)) => text
                            .get_or_insert_with(|| Cow::Owned(String::new()))
                            .to_mut()
                            .push(c),
                        Ok(None) => {
                            let resolved = resolve_xml_entity(&r)
                                .ok_or_else(|| Error::Unexpected(format!("&{};", &*r)))?;
                            push_text(&mut text, Cow::Borrowed(resolved));
                        }
                        Err(err) => return Err(Error::Unexpected(format!("not XML: {err}"))),
                    }
                    continue;
                }
                Event::Start(start) => Tag::Start(start),
                Event::End(end) => Tag::End(end),
                Event::Eof => return Err(Error::Unexpected("the answer ends early".to_string())),
                // `expand_empty_elements` makes an empty element a start
                // and an end, so none comes.
                Event::Empty(_)
                | Event::Comment(_)
                | Event::Decl(_)
                | Event::PI(_)
                | Event::DocType(_) => continue,
            };
            if let Some(text) = text {
                self.pending = Some(tag);
                return Ok(Tag::Text(text));
            }
            return Ok(tag);
        }
    }

    /// The next tag that isn't blank text.
    fn significant(&mut self) -> Result<Tag<'a>, Error> {
        loop {
            let tag = self.next_tag()?;
            if !blank(&tag) {
                return Ok(tag);
            }
        }
    }

    /// The next significant tag, which must start an element.
    fn next_start(&mut self) -> Result<BytesStart<'a>, Error> {
        match self.significant()? {
            Tag::Start(start) => Ok(start),
            other => Err(unexpected(&other)),
        }
    }

    /// The next significant tag, which must start `element`.
    fn open(&mut self, element: &str) -> Result<(), Error> {
        match self.significant()? {
            Tag::Start(start) if start.local_name().as_ref() == element => Ok(()),
            other => Err(unexpected(&other)),
        }
    }

    /// The next significant tag, which must end `element`.
    fn close(&mut self, element: &str) -> Result<(), Error> {
        match self.significant()? {
            Tag::End(end) if end.local_name().as_ref() == element => Ok(()),
            other => Err(unexpected(&other)),
        }
    }

    /// The text up to the end of `element` (none: empty), kept as it is.
    fn text_of(&mut self, element: &str) -> Result<Cow<'a, str>, Error> {
        match self.next_tag()? {
            Tag::Text(text) => {
                self.close(element)?;
                Ok(text)
            }
            Tag::End(end) if end.local_name().as_ref() == element => Ok(Cow::Borrowed("")),
            other => Err(unexpected(&other)),
        }
    }

    /// The value whose `<value>` was just read, and its `</value>`,
    /// nested at most [`MAX_DEPTH`] deep.
    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Unexpected("values nested too deep".to_string()));
        }
        let first = self.next_tag()?;
        let typed = match first {
            // An untyped value is a string (the spec).
            Tag::Text(text) => match self.next_tag()? {
                Tag::End(end) if end.local_name().as_ref() == "value" => {
                    return Ok(Value::Str(text.into_owned()));
                }
                Tag::Start(start) if text.trim().is_empty() => start,
                other => return Err(unexpected(&other)),
            },
            Tag::End(end) if end.local_name().as_ref() == "value" => {
                return Ok(Value::Str(String::new()));
            }
            Tag::Start(start) => start,
            other @ Tag::End(_) => return Err(unexpected(&other)),
        };
        let kind = typed.local_name();
        let value = match kind.as_ref() {
            "int" | "i4" | "i8" => {
                let text = self.text_of(kind.as_ref())?;
                Value::Int(text.trim().parse().map_err(|_| {
                    Error::Unexpected(format!("<{}> that isn't a whole number", kind.as_ref()))
                })?)
            }
            "string" => Value::Str(self.text_of("string")?.into_owned()),
            "array" => {
                self.open("data")?;
                let mut items = Vec::new();
                loop {
                    match self.significant()? {
                        Tag::Start(start) if start.local_name().as_ref() == "value" => {
                            items.push(self.value(depth + 1)?);
                        }
                        Tag::End(end) if end.local_name().as_ref() == "data" => break,
                        other => return Err(unexpected(&other)),
                    }
                }
                self.close("array")?;
                Value::Array(items)
            }
            "struct" => {
                let mut members = Vec::new();
                loop {
                    match self.significant()? {
                        Tag::Start(start) if start.local_name().as_ref() == "member" => {
                            self.open("name")?;
                            let key = self.text_of("name")?.into_owned();
                            self.open("value")?;
                            members.push((key, self.value(depth + 1)?));
                            self.close("member")?;
                        }
                        Tag::End(end) if end.local_name().as_ref() == "struct" => break,
                        other => return Err(unexpected(&other)),
                    }
                }
                Value::Struct(members)
            }
            other => return Err(Error::Unexpected(format!("a <{other}> value"))),
        };
        self.close("value")?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_method_call_is_written_and_escaped() {
        let call = String::from_utf8(
            method_call("d.multicall2", &["", "main", "d.message=", "<&>"]).unwrap(),
        )
        .unwrap();
        assert_eq!(
            call,
            "<?xml version=\"1.0\"?><methodCall><methodName>d.multicall2</methodName><params>\
             <param><value><string></string></value></param>\
             <param><value><string>main</string></value></param>\
             <param><value><string>d.message=</string></value></param>\
             <param><value><string>&lt;&amp;&gt;</string></value></param>\
             </params></methodCall>"
        );
        assert_eq!(
            method_call("system.hostname", &[]).unwrap(),
            b"<?xml version=\"1.0\"?><methodCall><methodName>system.hostname</methodName><params></params></methodCall>"
        );
    }

    /// A `system.multicall` as the convention writes it: one array of
    /// method structs, each with its parameters, text escaped.
    #[test]
    fn a_multicall_is_written_and_escaped() {
        let body = multicall(&[("d.multicall2", &["", "a<&b"]), ("x.rate", &[])]).unwrap();
        assert_eq!(
            String::from_utf8(body).unwrap(),
            concat!(
                r#"<?xml version="1.0"?><methodCall><methodName>system.multicall</methodName>"#,
                "<params><param><value><array><data>",
                "<value><struct><member><name>methodName</name><value><string>d.multicall2</string></value></member>",
                "<member><name>params</name><value><array><data><value><string></string></value>",
                "<value><string>a&lt;&amp;b</string></value></data></array></value></member></struct></value>",
                "<value><struct><member><name>methodName</name><value><string>x.rate</string></value></member>",
                "<member><name>params</name><value><array><data></data></array></value></member></struct></value>",
                "</data></array></value></param></params></methodCall>"
            )
        );
    }

    /// Each entry of a multicall's answer: its values, or its fault.
    #[test]
    fn multicall_results_are_each_calls_values_or_fault() {
        let fault = Value::Struct(vec![
            ("faultCode".into(), Value::Int(-506)),
            ("faultString".into(), Value::Str("no".into())),
        ]);
        let results = multicall_results(Value::Array(vec![
            Value::Array(vec![Value::Int(1)]),
            fault,
            Value::Int(2),
            Value::Array(Vec::new()),
        ]))
        .unwrap();
        assert_eq!(results[0], Ok(vec![Value::Int(1)]));
        assert_eq!(
            results[1],
            Err(Error::Fault {
                code: -506,
                message: "no".into()
            })
        );
        assert!(matches!(results[2], Err(Error::Unexpected(_))));
        assert_eq!(results[3], Ok(Vec::new()));
        std::assert_matches!(multicall_results(Value::Int(0)), Err(_));
    }

    /// int, i4, i8, string (typed, untyped, empty, escaped), and an array
    /// of arrays, laid out as rTorrent writes them.
    #[test]
    fn a_response_reads_every_type_rtorrent_sends() {
        let body = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<methodResponse>\n<params>\n\
            <param><value><array><data>\n\
            <value><array><data><value><i8>1</i8></value><value><i4>0</i4></value><value><string>Tracker: [a &amp; b]</string></value></data></array></value>\n\
            <value><array><data><value><int> 7 </int></value><value><i8>-9000000000</i8></value><value><string/></value></data></array></value>\n\
            </data></array></value></param>\n\
            <param><value>untyped &#x41;&#66;</value></param>\n\
            <param><value></value></param>\n\
            <param><value><string>  kept  </string></value></param>\n\
            <!-- a comment -->\
            </params>\n</methodResponse>\n";
        let params = response(body).unwrap();
        assert_eq!(
            params,
            [
                Value::Array(vec![
                    Value::Array(vec![
                        Value::Int(1),
                        Value::Int(0),
                        Value::Str("Tracker: [a & b]".into()),
                    ]),
                    Value::Array(vec![
                        Value::Int(7),
                        Value::Int(-9_000_000_000),
                        Value::Str(String::new()),
                    ]),
                ]),
                Value::Str("untyped AB".into()),
                Value::Str(String::new()),
                Value::Str("  kept  ".into()),
            ]
        );
        assert_eq!(params[1].str(), Some("untyped AB"));
        assert_eq!(params[1].int(), None);
        assert_eq!(Value::Int(3).int(), Some(3));
        assert_eq!(Value::Int(3).str(), None);
    }

    #[test]
    fn leading_char_refs_and_cdata_decode_into_strings() {
        let body = "<methodResponse><params>\
            <param><value><string>&#x41;bc</string></value></param>\
            <param><value><string><![CDATA[raw <&> text]]></string></value></param>\
            <param><value><string>pre<![CDATA[ & ]]>post</string></value></param>\
            </params></methodResponse>";
        assert_eq!(
            response(body).expect("response"),
            vec![
                Value::Str("Abc".into()),
                Value::Str("raw <&> text".into()),
                Value::Str("pre & post".into()),
            ]
        );
    }

    #[test]
    fn a_fault_is_its_code_and_message() {
        let body = "<methodResponse><fault><value><struct>\
            <member><name>faultCode</name><value><int>-506</int></value></member>\
            <member><name>faultString</name><value><string>Method 'x' not defined</string></value></member>\
            </struct></value></fault></methodResponse>";
        let err = response(body).unwrap_err();
        assert_eq!(
            err,
            Error::Fault {
                code: -506,
                message: "Method 'x' not defined".into()
            }
        );
        assert_eq!(err.to_string(), "fault -506: Method 'x' not defined");
        let no_code = "<methodResponse><fault><value><struct><member><name>faultString</name><value>x</value></member></struct></value></fault></methodResponse>";
        assert!(matches!(response(no_code), Err(Error::Unexpected(_))));
        let not_struct =
            "<methodResponse><fault><value><int>1</int></value></fault></methodResponse>";
        assert!(matches!(response(not_struct), Err(Error::Unexpected(_))));
    }

    /// What isn't an answer of these types is an error, never a panic.
    #[test]
    fn anything_else_is_an_unexpected_answer() {
        let deep = format!(
            "<methodResponse><params><param><value>{}<int>1</int>{}</value></param></params></methodResponse>",
            "<array><data><value>".repeat(40),
            "</value></data></array>".repeat(40)
        );
        for body in [
            "",
            "not xml <",
            "<html><body>401</body></html>",
            "<methodResponse><params><param><value><double>1.5</double></value></param></params></methodResponse>",
            "<methodResponse><params><param><value><int>x</int></value></param></params></methodResponse>",
            "<methodResponse><params><param><value><int>1</string></value></param></params></methodResponse>",
            "<methodResponse><params><param><value><string>a</string>",
            "<methodResponse><params><param><value>a<int>1</int></value></param></params></methodResponse>",
            "<methodResponse><params><param><value><string>&bogus;</string></value></param></params></methodResponse>",
            "<methodResponse><params><other/></params></methodResponse>",
            "<methodResponse><other/></methodResponse>",
            "<methodResponse><params><param><value><struct><nope/></struct></value></param></params></methodResponse>",
            "<methodResponse><params><param><value><array><data><x/></data></array></value></param></params></methodResponse>",
            "<methodResponse><params>text</params></methodResponse>",
            &deep,
        ] {
            assert!(
                matches!(response(body), Err(Error::Unexpected(_))),
                "{body}"
            );
        }
        assert_eq!(
            response(&deep).unwrap_err().to_string(),
            "unexpected answer: values nested too deep"
        );
    }
}
