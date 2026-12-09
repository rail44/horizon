use super::*;

#[test]
fn exa_needs_a_key_and_hides_it_in_what_it_answers() {
    assert!(Exa::with_key(None).is_none());
    assert!(Exa::with_key(Some("  ".into())).is_none());
    let exa = Exa::with_key(Some("secret-key".into())).unwrap();
    assert_eq!(exa.redact("bad key secret-key"), "bad key [REDACTED]");
    assert!(exa.asks_to_reach().is_none());
    assert_eq!(public_url("ftp://example.com".into()), None);
    assert!(public_url("https://example.com/a".into()).is_some());
}

#[test]
fn exa_is_asked_for_its_own_excerpts() {
    let body = ExaRequest {
        query: "rust",
        num_results: 8,
        contents: ExaContents { highlights: true },
    };
    assert_eq!(
        serde_json::to_value(&body).unwrap(),
        json!({ "query": "rust", "numResults": 8, "contents": { "highlights": true } })
    );
}

#[test]
fn the_public_server_is_called_alone_and_asks_a_person_first() {
    assert_eq!(
        public_request("rust", 8),
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "web_search_exa", "arguments": { "query": "rust", "numResults": 8 } },
        })
    );
    assert_eq!(
        ExaPublic::new().unwrap().asks_to_reach(),
        Some("mcp.exa.ai")
    );
}

/// An answer of the public server: `text` as its search tool's result, in
/// a stream's event.
fn streamed(text: &str, is_error: bool) -> Vec<u8> {
    let message = json!({
        "jsonrpc": "2.0", "id": 1,
        "result": { "content": [{ "type": "text", "text": text }], "isError": is_error },
    });
    format!("event: message\ndata: {message}\n\n").into_bytes()
}

#[test]
fn the_public_servers_results_are_read_from_the_text_it_writes() {
    let text = "Title: Streamable HTTP\nURL: https://example.com/a\nPublished: N/A\n\
                Author: N/A\nHighlights:\n> one\n\nsee below\n\n---\n\nnot a result yet\n\n\
                ---\n\nTitle: Second\nURL: https://example.com/b\nPublished: 2026-07-28\n\
                Author: Someone\nHighlights:\ntwo";
    let results = public_answer(StatusCode::OK, None, &streamed(text, false)).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].title, "Streamable HTTP");
    assert_eq!(results[0].url, "https://example.com/a");
    assert_eq!(results[0].published_date, None);
    assert_eq!(results[0].author, None);
    // A rule in the excerpts stays in them.
    assert_eq!(
        results[0].content,
        "> one\n\nsee below\n\n---\n\nnot a result yet"
    );
    assert_eq!(results[1].published_date.as_deref(), Some("2026-07-28"));
    assert_eq!(results[1].author.as_deref(), Some("Someone"));
    assert_eq!(results[1].content, "two");
    // One JSON object reads the same as a stream.
    let plain = String::from_utf8(streamed(text, false)).unwrap();
    let plain = plain.split_once("data: ").unwrap().1;
    assert_eq!(
        public_answer(StatusCode::OK, None, plain.as_bytes())
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn the_public_servers_refusals_say_why_and_that_a_key_lifts_its_limits() {
    let limited = public_answer(
        StatusCode::TOO_MANY_REQUESTS,
        Some("60"),
        br#"{"jsonrpc":"2.0","error":{"code":-32000,"message":"limit"},"id":1}"#,
    )
    .unwrap_err();
    assert!(
        limited.contains("free limit is reached (retry after 60)"),
        "{limited}"
    );
    let failed =
        public_answer(StatusCode::OK, None, &streamed("quota exhausted", true)).unwrap_err();
    assert!(failed.contains("quota exhausted"), "{failed}");
    let refused = public_answer(
        StatusCode::OK,
        None,
        br#"{"jsonrpc":"2.0","error":{"code":-32600,"message":"bad call"},"id":1}"#,
    )
    .unwrap_err();
    assert!(refused.contains("bad call"), "{refused}");
    for why in [limited, failed, refused] {
        assert!(why.contains("horizon-agent configure"), "{why}");
    }
    assert!(public_answer(StatusCode::OK, None, b"not json").is_err());
}

fn result(content: &str) -> SearchResult {
    SearchResult {
        title: "t".into(),
        url: "https://example.com".into(),
        content: content.into(),
        published_date: None,
        author: None,
    }
}

#[test]
fn the_excerpts_are_cut_in_all_and_results_past_it_keep_their_title_and_url() {
    let (results, truncated) = within(vec![result("abcd"), result("efgh"), result("ij")], 6);
    assert!(truncated);
    let contents: Vec<&str> = results
        .iter()
        .map(|result| result.content.as_str())
        .collect();
    assert_eq!(contents, ["abcd", "ef", ""]);
    assert_eq!(results[2].url, "https://example.com");
    let (_, truncated) = within(vec![result("abcd")], 4);
    assert!(!truncated);
}
