use super::*;

fn query(name: &str, args: &Value) -> Query {
    Query {
        name: name.into(),
        invocation_id: "read-1".into(),
        arguments: args.to_string(),
    }
}

#[test]
fn repository_tools_cannot_select_another_source_or_exceed_the_range() {
    let read = json!({"path":"src/lib.rs","first_line":1,"last_line":200});
    assert!(matches!(
        Action::parse(&query(READ, &read)),
        Some(Action::Read(_))
    ));
    for path in [
        "Cargo.toml",
        "nested/Cargo.lock",
        "src/credentials.rs",
        "tools/Makefile",
    ] {
        assert!(path_allowed(path), "{path}");
    }
    for path in [
        "secrets.json",
        "dev/.ENV.prod",
        "id_ed25519",
        "nested/Signing.KEY",
        "deploy/credentials.yaml",
        ".Git/config",
    ] {
        assert!(!path_allowed(path), "{path}");
    }
    for invalid in [
        json!({"repository_id":"other","path":"src/lib.rs","first_line":1,"last_line":200}),
        json!({"path":"src/lib.rs","first_line":0,"last_line":200}),
        json!({"path":"src/lib.rs","first_line":1,"last_line":201}),
        json!({"path":"../src/lib.rs","first_line":1,"last_line":2}),
        json!({"path":".env","first_line":1,"last_line":2}),
    ] {
        assert!(Action::parse(&query(READ, &invalid)).is_none());
    }
    assert!(
        Action::parse(&query(
            SEARCH,
            &json!({"prefix":"src/","query":"fn","after":"outside"})
        ))
        .is_none()
    );
}

#[test]
fn listing_and_search_keep_exact_paths_and_one_based_lines() {
    let files = [
        (".env", 10),
        ("src/a", 10),
        ("src/b", 12),
        ("src/c", 600_000),
        ("test", 4),
    ];
    let listed = list(
        &Page {
            prefix: "src/".into(),
            after: "src/a".into(),
        },
        files.into_iter(),
    );
    assert_eq!(listed.result["files"], json!([{"path":"src/b","bytes":12}]));
    let matches = matches_in("src/b", Some("α\nprint λ\nline\nλ"), "λ", "");
    assert_eq!((matches.first, matches.last), (2, 4));
    assert_eq!(matches.result["matches"][0]["line"], 2);
    assert_eq!(matches.result["matches"][1]["excerpt"], "λ");
}

#[test]
fn read_citation_binds_the_returned_range_to_the_commit() -> Result<(), &'static str> {
    let selected = RepositorySnapshot {
        repository_id: "repository".into(),
        commit_sha: "a".repeat(40),
        ..Default::default()
    };
    let read = lines(
        Read {
            path: "src/lib.rs".into(),
            first_line: 2,
            last_line: 5,
        },
        "one\ntwo\nthree",
    )
    .ok_or("missing lines")?;
    let citation = read.citation(&selected, &query(READ, &json!({})));
    assert_eq!((citation.first_line, citation.last_line), (2, 3));
    assert_eq!(citation.commit_sha, selected.commit_sha);
    assert_eq!(citation.path, "src/lib.rs");
    assert_eq!(citation.digest, digest(br#"{"lines":["two","three"]}"#));
    Ok(())
}
