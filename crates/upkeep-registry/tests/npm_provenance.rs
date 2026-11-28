//! Verify npm lock records against independently fetched publication metadata.
use serde_json::json;
use upkeep_registry::npm_provenance::locked_publications;

fn integrity(c: char) -> String {
    format!("sha512-{}==", c.to_string().repeat(86))
}
fn lock(url: &str, hash: &str) -> Vec<u8> {
    json!({"lockfileVersion":3,"packages":{
        "":{"name":"app"},
        "node_modules/@scope/pkg":{"version":"1.0.0","resolved":url,"integrity":hash},
        "node_modules/parent/node_modules/child":{"version":"2.0.0","resolved":"https://feed.example/child.tgz","integrity":integrity('C')}
    }}).to_string().into_bytes()
}
fn metadata(name: &str, version: &str, url: &str, hash: &str) -> Vec<u8> {
    json!({"name":name,"versions":{version:{"dist":{"tarball":url,"integrity":hash}}}})
        .to_string()
        .into_bytes()
}

#[test]
fn checks_each_direct_and_transitive_publication_against_its_own_feed()
-> Result<(), Box<dyn std::error::Error>> {
    let records = locked_publications(&lock("https://a.example/pkg.tgz", &integrity('A')))?;
    assert_eq!(records.len(), 2);
    let first = records
        .iter()
        .find(|r| r.name() == "@scope/pkg")
        .ok_or("missing scoped package")?;
    assert_eq!(first.version(), "1.0.0");
    assert!(
        first
            .verify(&metadata(
                "@scope/pkg",
                "1.0.0",
                "https://a.example/pkg.tgz",
                &integrity('A')
            ))
            .is_ok()
    );
    assert!(
        first
            .verify(&metadata(
                "@scope/pkg",
                "1.0.0",
                "https://b.example/pkg.tgz",
                &integrity('B')
            ))
            .is_err()
    );
    assert!(
        first
            .verify(&metadata(
                "@scope/pkg",
                "1.0.0",
                "https://a.example/pkg.tgz",
                &integrity('B')
            ))
            .is_err()
    );
    let child = records
        .iter()
        .find(|r| r.name() == "child")
        .ok_or("missing child")?;
    assert!(
        child
            .verify(&metadata(
                "child",
                "2.0.0",
                "https://feed.example/child.tgz",
                &integrity('C')
            ))
            .is_ok()
    );
    Ok(())
}

#[test]
fn refuses_unverifiable_or_secret_bearing_sources() {
    for url in [
        "file:../pkg.tgz",
        "https://user:secret@example.test/pkg.tgz",
        "https://example.test/pkg.tgz?token=secret",
    ] {
        assert!(locked_publications(&lock(url, &integrity('A'))).is_err());
    }
    assert!(locked_publications(&lock("https://example.test/pkg.tgz", "sha1-old")).is_err());
    let link = json!({"lockfileVersion":3,"packages":{"node_modules/pkg":{"link":true,"resolved":"../pkg"}}});
    assert!(locked_publications(link.to_string().as_bytes()).is_err());
}
