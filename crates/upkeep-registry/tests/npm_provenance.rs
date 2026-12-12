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

#[test]
fn npm_v2_legacy_tree_matches_every_package_and_dependency_edge()
-> Result<(), Box<dyn std::error::Error>> {
    use upkeep_registry::npm_provenance::verify_dependency_graph;
    let hash_a = integrity('A');
    let hash_b = integrity('B');
    let hash_c = integrity('C');
    let manifest =
        json!({"dependencies":{"parent":"1.0.0","@node_modules/child":"1.0.0"}}).to_string();
    let valid = json!({"lockfileVersion":2,"packages":{
        "":{"dependencies":{"parent":"1.0.0","@node_modules/child":"1.0.0"}},
        "node_modules/parent":{"version":"1.0.0","resolved":"https://feed.test/p.tgz","integrity":hash_a,"dependencies":{"@node_modules/child":"^2.0.0"}},
        "node_modules/@node_modules/child":{"version":"1.0.0","resolved":"https://feed.test/c1.tgz","integrity":hash_b},
        "node_modules/parent/node_modules/@node_modules/child":{"version":"2.0.0","resolved":"https://feed.test/c2.tgz","integrity":hash_c}
    },"dependencies":{
        "@node_modules/child":{"version":"1.0.0","resolved":"https://feed.test/c1.tgz","integrity":hash_b},
        "parent":{"version":"1.0.0","resolved":"https://feed.test/p.tgz","integrity":hash_a,"requires":{"@node_modules/child":"^2.0.0"},"dependencies":{
            "@node_modules/child":{"version":"2.0.0","resolved":"https://feed.test/c2.tgz","integrity":hash_c}
        }}
    }});
    let lock = valid.to_string();
    let records = locked_publications(lock.as_bytes())?;
    assert!(verify_dependency_graph(&records, manifest.as_bytes(), lock.as_bytes()).is_ok());
    for (key, replacement) in [
        ("version", json!("9.9.9")),
        ("resolved", json!("https://other.test/p.tgz")),
        ("integrity", json!(integrity('X'))),
        ("requires", json!({"@node_modules/child":"^1.0.0"})),
    ] {
        let mut tampered = valid.clone();
        tampered["dependencies"]["parent"][key] = replacement;
        assert!(
            locked_publications(tampered.to_string().as_bytes()).is_err(),
            "{key}"
        );
    }
    let mut nested_tampered = valid.clone();
    nested_tampered["dependencies"]["parent"]["dependencies"]["@node_modules/child"]["integrity"] =
        json!(integrity('X'));
    assert!(locked_publications(nested_tampered.to_string().as_bytes()).is_err());
    for field in [
        "optional",
        "devOptional",
        "peer",
        "bundled",
        "inBundle",
        "link",
    ] {
        let mut unsupported = valid.clone();
        unsupported["dependencies"]["parent"][field] = json!(true);
        assert!(
            locked_publications(unsupported.to_string().as_bytes()).is_err(),
            "{field}"
        );
    }
    let mut missing = valid.clone();
    missing["dependencies"]["parent"]
        .as_object_mut()
        .ok_or("parent missing")?
        .remove("dependencies");
    assert!(locked_publications(missing.to_string().as_bytes()).is_err());
    let mut extra = valid.clone();
    extra["dependencies"]["extra"] =
        json!({"version":"1.0.0","resolved":"https://feed.test/extra.tgz","integrity":hash_a});
    assert!(locked_publications(extra.to_string().as_bytes()).is_err());
    Ok(())
}

#[test]
fn private_graph_rejects_root_bundle_declarations() -> Result<(), Box<dyn std::error::Error>> {
    use upkeep_registry::npm_provenance::verify_dependency_graph;
    for field in ["bundleDependencies", "bundledDependencies"] {
        let mut manifest = json!({"dependencies":{"pkg":"1.0.0"}});
        let mut lock = json!({"lockfileVersion":3,"packages":{"":{"dependencies":{"pkg":"1.0.0"}},"node_modules/pkg":{"version":"1.0.0","resolved":"https://feed.test/pkg.tgz","integrity":integrity('A')}}});
        let records = locked_publications(lock.to_string().as_bytes())?;
        manifest[field] = json!(["pkg"]);
        assert!(
            verify_dependency_graph(
                &records,
                manifest.to_string().as_bytes(),
                lock.to_string().as_bytes()
            )
            .is_err()
        );
        manifest
            .as_object_mut()
            .ok_or("invalid manifest")?
            .remove(field);
        lock["packages"][""][field] = json!(["pkg"]);
        assert!(
            verify_dependency_graph(
                &records,
                manifest.to_string().as_bytes(),
                lock.to_string().as_bytes()
            )
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn dev_classification_matches_both_v2_views_and_dependency_reachability()
-> Result<(), Box<dyn std::error::Error>> {
    use upkeep_registry::npm_provenance::verify_dependency_graph;
    let mut lock = json!({"lockfileVersion":2,"packages":{
        "":{"dependencies":{"prod":"1.0.0"},"devDependencies":{"tool":"1.0.0"}},
        "node_modules/prod":{"version":"1.0.0","resolved":"https://feed.test/p.tgz","integrity":integrity('P'),"dependencies":{"shared":"1.0.0"}},
        "node_modules/tool":{"version":"1.0.0","resolved":"https://feed.test/t.tgz","integrity":integrity('T'),"dev":true,"dependencies":{"shared":"1.0.0","devchild":"1.0.0"}},
        "node_modules/shared":{"version":"1.0.0","resolved":"https://feed.test/s.tgz","integrity":integrity('S')},
        "node_modules/devchild":{"version":"1.0.0","resolved":"https://feed.test/d.tgz","integrity":integrity('D'),"dev":true}
    },"dependencies":{
        "prod":{"version":"1.0.0","resolved":"https://feed.test/p.tgz","integrity":integrity('P'),"requires":{"shared":"1.0.0"}},
        "tool":{"version":"1.0.0","resolved":"https://feed.test/t.tgz","integrity":integrity('T'),"dev":true,"requires":{"shared":"1.0.0","devchild":"1.0.0"}},
        "shared":{"version":"1.0.0","resolved":"https://feed.test/s.tgz","integrity":integrity('S')},
        "devchild":{"version":"1.0.0","resolved":"https://feed.test/d.tgz","integrity":integrity('D'),"dev":true}
    }});
    let manifest =
        json!({"dependencies":{"prod":"1.0.0"},"devDependencies":{"tool":"1.0.0"}}).to_string();
    let encoded = lock.to_string();
    let records = locked_publications(encoded.as_bytes())?;
    assert!(verify_dependency_graph(&records, manifest.as_bytes(), encoded.as_bytes()).is_ok());
    lock["dependencies"]["tool"]["dev"] = json!(false);
    assert!(locked_publications(lock.to_string().as_bytes()).is_err());
    lock["packages"]["node_modules/tool"]["dev"] = json!(false);
    let encoded = lock.to_string();
    assert!(
        verify_dependency_graph(
            &locked_publications(encoded.as_bytes())?,
            manifest.as_bytes(),
            encoded.as_bytes()
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn unsupported_flag_only_packages_and_legacy_records_fail_closed() {
    for flag in ["optional", "peer", "devOptional", "extraneous", "bundled"] {
        let mut entry = json!({"version":"1.0.0","resolved":"https://feed.test/pkg.tgz","integrity":integrity('A')});
        entry[flag] = json!(true);
        let lock = json!({"lockfileVersion":3,"packages":{"node_modules/pkg":entry}}).to_string();
        assert!(locked_publications(lock.as_bytes()).is_err(), "{flag}");
        let legacy = json!({"lockfileVersion":2,"packages":{"node_modules/pkg":{"version":"1.0.0","resolved":"https://feed.test/pkg.tgz","integrity":integrity('A')}},"dependencies":{"pkg":entry}}).to_string();
        assert!(locked_publications(legacy.as_bytes()).is_err(), "{flag}");
    }
}

#[test]
fn rejects_unsupported_feed_edges_even_with_matching_dist() -> Result<(), Box<dyn std::error::Error>>
{
    let url = "https://a.example/pkg.tgz";
    let hash = integrity('A');
    let records = locked_publications(&lock(url, &hash))?;
    let package = records
        .iter()
        .find(|r| r.name() == "@scope/pkg")
        .ok_or("missing package")?;
    for (field, value) in [
        ("peerDependencies", json!({"other":"1"})),
        ("optionalDependencies", json!({"other":"1"})),
        ("bundleDependencies", json!([])),
        ("bundledDependencies", json!(false)),
    ] {
        let mut feed: serde_json::Value =
            serde_json::from_slice(&metadata("@scope/pkg", "1.0.0", url, &hash))?;
        feed["versions"]["1.0.0"][field] = value;
        assert!(
            package.verify(&serde_json::to_vec(&feed)?).is_err(),
            "{field}"
        );
    }
    Ok(())
}

#[test]
fn validates_each_installation_segment_before_selecting_the_leaf()
-> Result<(), Box<dyn std::error::Error>> {
    let at = |path: &str| {
        json!({"lockfileVersion":3,"packages":{path:{
            "version":"1.0.0","resolved":"https://feed.test/pkg.tgz","integrity":integrity('A')
        }}})
        .to_string()
    };
    let valid = at("node_modules/@scope/parent/node_modules/@scope/pkg");
    let records = locked_publications(valid.as_bytes())?;
    assert_eq!(records[0].name(), "@scope/pkg");
    for parent in [
        "@/parent",
        "@scope",
        ".hidden",
        "@scope/.hidden",
        &"p".repeat(215),
    ] {
        let invalid = at(&format!("node_modules/{parent}/node_modules/pkg"));
        assert!(locked_publications(invalid.as_bytes()).is_err(), "{parent}");
    }
    Ok(())
}

#[test]
fn nearest_ancestor_wins_over_a_satisfying_root_copy() -> Result<(), Box<dyn std::error::Error>> {
    use upkeep_registry::npm_provenance::verify_dependency_graph;
    let manifest = json!({"dependencies":{"parent":"1","child":"1"}});
    let entry = |version: &str| json!({"version":version,"resolved":"https://feed.test/pkg.tgz","integrity":integrity('A')});
    let mut lock = json!({"lockfileVersion":3,"packages":{
        "":manifest,
        "node_modules/parent":entry("1.0.0"),
        "node_modules/child":entry("1.0.0"),
        "node_modules/parent/node_modules/child":entry("2.0.0"),
        "node_modules/parent/node_modules/helper":entry("1.0.0")
    }});
    lock["packages"]["node_modules/parent"]["dependencies"] = json!({"child":"2","helper":"1"});
    for version in ["2", "1"] {
        lock["packages"]["node_modules/parent/node_modules/helper"]["dependencies"] =
            json!({"child":version});
        let bytes = serde_json::to_vec(&lock)?;
        let records = locked_publications(&bytes)?;
        let result = verify_dependency_graph(&records, &serde_json::to_vec(&manifest)?, &bytes);
        assert_eq!(result.is_ok(), version == "2");
    }
    Ok(())
}
