use super::fence::{refused_host, settings};
use super::*;
use serde_json::json;

#[test]
fn containment_becomes_fence_settings() {
    let containment = Containment {
        writable: vec!["/work/tree".into(), "/home/u/.cargo".into()],
        read_only: vec!["/work/tree/.git".into()],
        domains: vec!["crates.io".into(), "*.crates.io".into()],
        temp_dir: Some("/run/tmp/session".into()),
    };

    assert_eq!(
        settings(&containment),
        json!({
            "network": {
                "allowedDomains": ["crates.io", "*.crates.io"],
                "deniedDomains": [],
            },
            "filesystem": {
                "allowWrite": ["/work/tree", "/home/u/.cargo", "/run/tmp/session"],
                "denyWrite": ["/work/tree/.git"],
            },
            "command": { "useDefaults": false },
        })
    );
}

#[test]
fn a_call_with_a_temp_dir_makes_tmp_unwritable_before_the_script() {
    let scratch = tempfile::tempdir().unwrap();
    let containment = Containment {
        temp_dir: Some("/run/tmp/session".into()),
        ..Containment::default()
    };
    let contained = FenceRuntime::new("fence")
        .contain("echo hi", &containment, scratch.path())
        .unwrap();
    let script = contained
        .command
        .get_args()
        .last()
        .expect("the script is the last argument")
        .to_string_lossy()
        .into_owned();

    assert!(
        script.starts_with("export TMPDIR='/run/tmp/session'\n"),
        "{script}"
    );
    #[cfg(target_os = "linux")]
    assert!(script.contains("\nchmod 555 /tmp"), "{script}");
    assert!(script.ends_with("echo hi"), "{script}");
}

#[test]
fn a_call_without_a_temp_dir_leaves_the_runtimes_tmpdir_alone() {
    let scratch = tempfile::tempdir().unwrap();
    let contained = FenceRuntime::new("fence")
        .contain("echo hi", &Containment::default(), scratch.path())
        .unwrap();
    let script = contained
        .command
        .get_args()
        .last()
        .expect("the script is the last argument")
        .to_string_lossy()
        .into_owned();

    assert_eq!(script, "echo hi");
}

#[test]
fn an_empty_containment_writes_nothing_and_reaches_nothing() {
    assert_eq!(
        settings(&Containment::default()),
        json!({
            "network": { "allowedDomains": [], "deniedDomains": [] },
            "filesystem": { "allowWrite": [], "denyWrite": [] },
            "command": { "useDefaults": false },
        })
    );
}

#[test]
fn refused_hosts_are_read_from_both_proxies_lines() {
    assert_eq!(
        refused_host(
            "[fence:http] 11:08:14 ✗ CONNECT 403 example.com https://example.com:443 (0s)"
        )
        .as_deref(),
        Some("example.com")
    );
    assert_eq!(
        refused_host("[fence:socks] 11:08:14 ✗ CONNECT example.org:443 BLOCKED").as_deref(),
        Some("example.org")
    );
    assert_eq!(
        refused_host("[fence:socks] 11:08:14 ✗ CONNECT [::1]:22 BLOCKED").as_deref(),
        Some("::1")
    );
    assert_eq!(refused_host("curl: (7) CONNECT tunnel failed"), None);
    assert_eq!(
        refused_host("[fence:http] 11:08:14 ✓ CONNECT 200 crates.io"),
        None
    );
}

#[test]
fn each_refused_host_is_listed_once() {
    let fence = FenceRuntime::new("fence");
    let stderr = "[fence:http] 1 ✗ CONNECT 403 a.example https://a.example:443 (0s)\n\
                  curl: (7) CONNECT tunnel failed\n\
                  [fence:socks] 1 ✗ CONNECT a.example:443 BLOCKED\n\
                  [fence:socks] 1 ✗ CONNECT b.example:22 BLOCKED\n";
    assert_eq!(fence.refused_hosts(stderr), ["a.example", "b.example"]);
}

#[test]
fn a_missing_binary_is_unavailable() {
    let fence = FenceRuntime::new("/nonexistent/fence");
    let error = fence.probe().unwrap_err();
    assert!(error.0.contains("/nonexistent/fence"), "{error}");
}
