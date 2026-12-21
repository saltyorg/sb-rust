use super::*;

#[test]
fn a_method_call_is_written_and_escaped() {
    let call =
        String::from_utf8(method_call("d.multicall2", &["", "main", "d.message=", "<&>"]).unwrap())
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
    let not_struct = "<methodResponse><fault><value><int>1</int></value></fault></methodResponse>";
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
    let deep_structs = format!(
        "<methodResponse><params><param><value>{}<int>1</int>{}</value></param></params></methodResponse>",
        "<struct><member><name>n</name><value>".repeat(40),
        "</value></member></struct>".repeat(40)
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
    for deep in [&deep, &deep_structs] {
        assert_eq!(
            response(deep).unwrap_err().to_string(),
            "unexpected answer: values nested too deep"
        );
    }
}

/// An end tag that isn't the open element's is quick-xml's error at
/// every place an end is read: `Walk` leaves the names to it.
#[test]
fn a_mismatched_end_tag_is_an_unexpected_answer() {
    let whole = "<methodResponse><params><param><value><array><data><value><struct><member><name>n</name><value><i4>1</i4></value></member></struct></value><value><string>s</string></value><value>bare</value><value></value></data></array></value></param></params></methodResponse>";
    response(whole).expect("the whole answer reads");
    for (at, _) in whole.match_indices("</") {
        let end = at + whole[at..].find('>').expect("a whole tag");
        let body = format!("{}</other{}", &whole[..at], &whole[end..]);
        let err = response(&body).expect_err(&body).to_string();
        assert!(err.contains("`</other>`"), "{body}: {err}");
    }
}

/// A reference to no character names what is wrong with it: quick-xml
/// keeps the reason in its error's causes.
#[test]
fn a_bad_character_reference_is_named() {
    let body = "<methodResponse><params><param><value>&#x110000;</value></param></params></methodResponse>";
    assert_eq!(
        response(body).unwrap_err().to_string(),
        "unexpected answer: not XML: ill-formed XML: invalid character reference: 0x110000 is not a valid codepoint"
    );
}
