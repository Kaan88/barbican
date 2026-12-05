use super::*;
use crate::{jmap, recovery::Entry, rte::{self, html, model::Doc}};
use serde_json::{json, Value};

fn wire(out: &jmap::Outgoing, draft: bool) -> Value {
    jmap::build_email_object(out, &json!({"email":"self@example.test"}), "fixture-box", draft, "self@example.test").unwrap()
}

fn record(rows: &mut Vec<Value>, name: &str, plain: bool, c: &mut Composer) {
    c.sync_body();
    rows.push(json!({
        "case": name, "plain_text_only": plain,
        "send": wire(&compose::outgoing(&c.form()), false),
        "draft": wire(&compose::outgoing(&c.saved_form()), true),
    }));
}

fn message() -> Value {
    // No receivedAt: the protocol fixtures exercise attribution without baking
    // the machine's local offset or timezone rules into the golden.
    json!({
        "id": "original", "subject": "Fixture subject",
        "from": [{"email":"sender@example.test","name":"Fixture Sender"}],
        "to": [{"email":"self@example.test"}],
        "htmlBody": [{"partId":"h","type":"text/html"}],
        "textBody": [{"partId":"t","type":"text/plain"}],
        "bodyValues": {"h":{"value":"<p>Original <b>text</b><img src=\"cid:quoted-image\" alt=\"Photo\"></p>"},"t":{"value":"Original text"}},
        "attachments": [
            {"cid":"quoted-image","blobId":"quoted-blob","type":"image/png","name":"Quoted.png","size":20},
            {"blobId":"pdf-blob","type":"application/pdf","name":"Agenda.pdf","size":32}
        ]
    })
}

fn signed(opening: &compose::Opening) -> Composer {
    let signature = crate::identities::clean_signature_html(
        r#"<p><b>Robin</b> <a href="https://example.test/info">Info</a> <a href="tel:5550">Phone</a> <a href="./card">Card</a></p>"#);
    let (sender, _) = compose::set_identities("self@example.test", "", &[json!({
        "id": "identity", "email":"self@example.test", "htmlSignature": signature
    })], &opening.reply);
    assert!(compose::apply_signature(sender as i32));
    Composer::new("Fixture", "", opening)
}

fn native_join(rows: &mut Vec<Value>, c: &mut Composer, name: &str, plain: bool, first: &str) {
    use mdshared_ui::{gfx::Gfx, keys::{KeyName, Mods}, textarea::Outcome};
    let mut gfx = Gfx::new();
    let area = Area::new(Rect::new(0.0, 0.0, 360.0, 160.0), Face::Ui, 14.0, 1.0);
    let at = c.body.text().find(first).unwrap() + first.len();
    assert_eq!(c.body.text().as_bytes()[at], b'\n');
    c.body.select_range(at..at + 1);
    assert_eq!(c.body.key(&mut gfx, area, &KeyName::Char(','), Mods::default(), Some(", ")), Outcome::Edited);
    c.body_dirty = true;
    c.track_quote();
    record(rows, name, plain, c);
    let ctrl = Mods { ctrl: true, ..Mods::default() };
    for (suffix, key) in [("undo", 'z'), ("redo", 'y')] {
        assert_eq!(c.body.key(&mut gfx, area, &KeyName::Char(key), ctrl, None), Outcome::Edited);
        c.body_dirty = true;
        c.track_quote();
        record(rows, &format!("{name} {suffix}"), plain, c);
    }
}

fn recovery_composer(saved: &jmap::Outgoing) -> (Composer, Value) {
    let entry = Entry::from_outgoing("entry", "fixture", "Recovered", "", 0, saved);
    let (doc, quoted_inline, complete) = entry.document();
    let restored = entry.to_outgoing();
    compose::set_recovered(compose::Recovered {
        in_reply_to: vec![], references: vec![], answering: None, forwarding: false,
        attachments: entry.attachments(), draft_id: restored.replaces_draft.clone(), draft_account: None, quoted_inline,
    });
    rte::set_doc(doc);
    let mut c = Composer::new("Recovered", "", &compose::Opening::default());
    c.recovered_html = entry.html.is_some();
    (c, json!({"complete":complete,"wire":wire(&restored, true)}))
}

#[test]
fn flag_off_matches_dfca648_outgoing() {
    use compose::ComposeKind::{Forward, New, Reply};
    assert_ne!(std::env::var("MDMAIL_RICH_COMPOSE").as_deref(), Ok("1"));
    // Tests that install the live settings singleton can otherwise redirect
    // set_pref away from this corpus's private settings cache.
    let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
    let _prefs = crate::settings::CacheScope::new();
    crate::settings::set_pref("signatureSeparatorEnabled", json!(false));
    crate::settings::set_pref("signaturePosition", json!("below_quote"));
    let mut rows = Vec::new();
    for plain in [false, true] {
        crate::settings::set_pref("plainTextMode", json!(plain));
        let opening = compose::start(New, None, "self@example.test", &[]);
        let mut c = Composer::new("New", "", &opening);
        assert!(c.replace_body_range(0..0, "First\nSecond"));
        record(&mut rows, "new draft", plain, &mut c);

        let opening = compose::start(New, None, "self@example.test", &[]);
        let mut c = signed(&opening);
        assert!(c.replace_body_range(0..0, "One\nTwo\n\n"));
        c.sync_body();
        assert!(c.replace_body_range(3..4, " "));
        record(&mut rows, "HTML signature and multiline edit", plain, &mut c);

        for open in [false, true] {
            let m = message();
            let opening = compose::start(Reply, Some(&m), "self@example.test", &[]);
            let mut c = signed(&opening);
            assert!(c.replace_body_range(0..0, "My reply"));
            c.sync_body();
            if open { c.toggle_quote(); }
            let end = c.body.text().len();
            assert!(c.replace_body_range(end..end, "\n"));
            c.sync_body();
            let name = c.body.text().find("Robin").unwrap();
            assert!(c.replace_body_range(name..name + 1, "X"));
            record(&mut rows, if open { "unfolded signed reply" } else { "folded signed reply" }, plain, &mut c);
        }

        let m = message();
        let opening = compose::start(Reply, Some(&m), "self@example.test", &[]);
        let mut c = signed(&opening);
        assert!(c.replace_body_range(0..0, "Hi\nthere"));
        c.sync_body();
        native_join(&mut rows, &mut c, "signed reply line-break join", plain, "Hi");

        let mut reopened = m.clone();
        let mut doc = rte::doc();
        doc.blocks[0].runs[0].marks.bold = true;
        reopened["id"] = json!("formatted-reply");
        reopened["bodyValues"]["h"]["value"] = json!(html::export(&doc));
        let opens = compose::composer_draft(&reopened);
        let (opening, _) = compose::start_draft(&reopened);
        let mut c = Composer::new("Reopened reply", "", &opening);
        record(&mut rows, "formatted reopened reply", plain, &mut c);
        rows.last_mut().unwrap()["reopens"] = json!(opens);

        let m = message();
        let opening = compose::start(Forward, Some(&m), "self@example.test", &[]);
        let mut c = Composer::new("Forward", "", &opening);
        assert!(c.replace_body_range(0..0, "Forwarding"));
        record(&mut rows, "forward with regular and related parts", plain, &mut c);

        for (name, markup, inline) in [
            ("table", "<p>Plan</p><table><tr><td>A</td><td>B</td></tr></table>", vec![]),
            ("CID image", "<p>Photo</p><img src=\"cid:photo\" alt=\"A photo\"><p>After</p>", vec![
                json!({"cid":"photo","blobId":"photo-blob","type":"image/png","name":"Photo.png","size":24})
            ]),
        ] {
            let doc = Doc { blocks: html::import(markup) };
            let m = json!({
                "id": "saved", "htmlBody": [{"partId":"h","type":"text/html"}],
                "bodyValues":{"h":{"value":html::export(&doc)}},"attachments":inline
            });
            let opens = compose::composer_draft(&m);
            let (opening, _) = compose::start_draft(&m);
            let mut c = Composer::new("Draft", "", &opening);
            assert!(c.replace_body_range(0..0, "New "));
            record(&mut rows, name, plain, &mut c);
            rows.last_mut().unwrap()["reopens"] = json!(opens);
        }

        let saved = jmap::Outgoing {
            text: "Recovered\nPhoto\n[Image]".into(),
            html: Some(html::export(&Doc { blocks: html::import("<h2>Recovered</h2><p>Photo</p><img src=\"cid:recovered\">") })),
            inline: vec![("recovered".into(), jmap::Attachment { blob_id: "recovered-blob".into(), mime: "image/png".into(), name: "Image.png".into(), size: 64 })],
            attachments: vec![jmap::Attachment { blob_id: "recover-pdf".into(), mime: "application/pdf".into(), name: "Paper.pdf".into(), size: 70 }],
            replaces_draft: Some("recovered-draft".into()), ..Default::default()
        };
        let (mut c, recovery) = recovery_composer(&saved);
        record(&mut rows, "crash recovery", plain, &mut c);
        rows.last_mut().unwrap()["recovery"] = recovery;

        let saved = jmap::Outgoing {
            text: "Alpha\nBeta\nRobin".into(),
            html: Some(html::export(&Doc { blocks: html::import("<p>Alpha</p><p>Beta</p><p><b>Robin</b></p>") })),
            draft_signature: Some((2, 3)), replaces_draft: Some("recovered-signature".into()), ..Default::default()
        };
        let (mut c, _) = recovery_composer(&saved);
        native_join(&mut rows, &mut c, "recovered HTML line-break join", plain, "Alpha");
    }
    let actual = serde_json::to_string_pretty(&rows).unwrap() + "\n";
    if let Some(path) = std::env::var_os("MDMAIL_EQUIVALENCE_OUTPUT") {
        std::fs::write(path, &actual).unwrap();
    } else {
        let golden = include_str!("../../tests/fixtures/compose-dfca648.json").replace("\r\n", "\n");
        if actual != golden {
            let at = actual.bytes().zip(golden.bytes()).position(|(a, b)| a != b).unwrap_or(actual.len().min(golden.len()));
            let line = actual.as_bytes()[..at].iter().filter(|b| **b == b'\n').count();
            panic!("flag-off wire output diverged at byte {at}, line {}\nbranch: {:?}\nmain:   {:?}", line + 1,
                actual.lines().nth(line), golden.lines().nth(line));
        }
    }
}
