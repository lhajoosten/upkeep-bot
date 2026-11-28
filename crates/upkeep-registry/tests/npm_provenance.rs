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
fn unrelated_legacy_metadata_does_not_hide_a_verifiable_publication()
-> Result<(), Box<dyn std::error::Error>> {
    let records = locked_publications(&lock("https://a.example/pkg.tgz", &integrity('A')))?;
    let entry = records
        .iter()
        .find(|r| r.name() == "@scope/pkg")
        .ok_or("missing package")?;
    let body = json!({"name":"@scope/pkg", "versions":{
        "0.1.0":{"dist":{"shasum":"old-sha1"}},
        "0.2.0":{},
        "1.0.0":{"dist":{"tarball":"https://a.example/pkg.tgz","integrity":integrity('A')}}
    }})
    .to_string();
    assert!(entry.verify(body.as_bytes()).is_ok());
    let no_integrity = json!({"name":"@scope/pkg","versions":{"1.0.0":{"dist":{"tarball":"https://a.example/pkg.tgz","shasum":"old-sha1"}}}}).to_string();
    assert!(entry.verify(no_integrity.as_bytes()).is_err());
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

#[test]
fn validates_published_dependencies_and_nested_resolution() -> Result<(), Box<dyn std::error::Error>>
{
    use upkeep_registry::npm_provenance::verify_dependency_graph;
    let value = json!({"lockfileVersion":3,"packages":{
        "":{"dependencies":{"parent":"1.0.0","child":"1.0.0"}},
        "node_modules/parent":{"version":"1.0.0","resolved":"https://feed.test/parent.tgz","integrity":integrity('P'),"dependencies":{"child":"^2.0.0"}},
        "node_modules/child":{"version":"1.0.0","resolved":"https://feed.test/child1.tgz","integrity":integrity('A')},
        "node_modules/parent/node_modules/child":{"version":"2.0.0","resolved":"https://feed.test/child2.tgz","integrity":integrity('B')}
    }});
    let serialized = value.to_string();
    let manifest = json!({"dependencies":{"parent":"1.0.0","child":"1.0.0"}}).to_string();
    let records = locked_publications(serialized.as_bytes())?;
    assert!(verify_dependency_graph(&records, manifest.as_bytes(), serialized.as_bytes()).is_ok());
    let mismatch = json!({"dependencies":{"parent":"1.0.0"}}).to_string();
    assert!(verify_dependency_graph(&records, mismatch.as_bytes(), serialized.as_bytes()).is_err());
    let mut orphan = value.clone();
    orphan["packages"]["node_modules/orphan"] = json!({"version":"1.0.0","resolved":"https://feed.test/orphan.tgz","integrity":integrity('O')});
    let orphan = orphan.to_string();
    assert!(
        verify_dependency_graph(
            &locked_publications(orphan.as_bytes())?,
            manifest.as_bytes(),
            orphan.as_bytes()
        )
        .is_err()
    );
    let parent = records
        .iter()
        .find(|r| r.name() == "parent")
        .ok_or("missing parent")?;
    let authentic = json!({"name":"parent","versions":{"1.0.0":{"dependencies":{"child":"^2.0.0"},"dist":{"tarball":"https://feed.test/parent.tgz","integrity":integrity('P')}}}}).to_string();
    assert!(parent.verify(authentic.as_bytes()).is_ok());
    let tampered = json!({"name":"parent","versions":{"1.0.0":{"dist":{"tarball":"https://feed.test/parent.tgz","integrity":integrity('P')}}}}).to_string();
    assert!(parent.verify(tampered.as_bytes()).is_err());
    let missing = json!({"lockfileVersion":3,"packages":{"node_modules/parent":{"version":"1.0.0","resolved":"https://feed.test/parent.tgz","integrity":integrity('P'),"dependencies":{"child":"^2.0.0"}}}}).to_string();
    assert!(
        verify_dependency_graph(
            &locked_publications(missing.as_bytes())?,
            manifest.as_bytes(),
            missing.as_bytes()
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn refuses_optional_peer_and_bundled_dependencies() {
    for field in ["optionalDependencies", "peerDependencies"] {
        let mut entry = json!({"version":"1.0.0","resolved":"https://feed.test/pkg.tgz","integrity":integrity('A')});
        entry[field] = json!({"other":"^1.0.0"});
        let lock = json!({"lockfileVersion":3,"packages":{"node_modules/pkg":entry}}).to_string();
        assert!(locked_publications(lock.as_bytes()).is_err());
    }
    let lock = json!({"lockfileVersion":3,"packages":{"node_modules/pkg":{"version":"1.0.0","resolved":"https://feed.test/pkg.tgz","integrity":integrity('A'),"inBundle":true}}}).to_string();
    assert!(locked_publications(lock.as_bytes()).is_err());
}
