//! Received attachments (`docs/DAILY_DRIVER_PLAN.md` §4): fetched from the
//! provider once and served from the cache after; an unsafe filename lands
//! under a safe one; inline parts come back as `data:` URIs with the part's
//! type, except that an HTML part is served as text; and maintenance evicts
//! least recently opened first to a size cap. The type rule for inline
//! parts (an HTML part is served as text) is a unit test in `attachments.rs`.

use riddle_app::attachments::safe_filename;
use riddle_core::*;
use riddle_store::repo;
use serde_json::json;
use std::sync::Arc;

mod common;

async fn booted() -> (Arc<riddle_app::App>, Dig) {
    let (app, ops) = common::boot_scripted(true, |_| {}).await;
    let dig =
        common::fixture_dig_synced(&app, &ops, "Work", "me@example.com", 5, 60, json!({})).await;
    (app, dig)
}

/// A message with a real (non-inline) attachment and an inline logo.
fn an_invoice(app: &riddle_app::App, dig: &Dig) -> Message {
    let store = app.stores.dig(&dig.id).unwrap();
    let ids = repo::messages::ids_since(
        &store,
        &(chrono::Utc::now() - chrono::Duration::days(3650)),
        10_000,
    )
    .unwrap();
    ids.iter()
        .filter_map(|id| repo::messages::get(&store, &dig.id, id).unwrap())
        .find(|m| {
            m.attachments
                .iter()
                .any(|a| a.mime_type == "application/pdf")
                && m.attachments.iter().any(|a| a.content_id.is_some())
        })
        .expect("the fixture has an invoice with an inline logo")
}

fn provider_calls(app: &riddle_app::App, dig: &Dig, name: &str) -> u64 {
    app.services
        .require::<riddle_mail::registry::ProviderRegistry>()
        .unwrap()
        .fixture(&dig.id)
        .unwrap()
        .call_count(name)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetching_an_attachment_caches_it_and_the_second_open_reads_no_provider() {
    let (app, dig) = booted().await;
    let m = an_invoice(&app, &dig);
    let pdf = m
        .attachments
        .iter()
        .find(|a| a.mime_type == "application/pdf")
        .unwrap();
    let aid = pdf.provider_id.clone().unwrap();
    let before = provider_calls(&app, &dig, "get_attachment");

    let first = app.fetch_attachment(&dig.id, &m.id, &aid).await.unwrap();
    assert!(!first.cached);
    assert_eq!(first.filename, pdf.filename);
    assert_eq!(first.mime_type, "application/pdf");
    let bytes = std::fs::read(&first.path).unwrap();
    assert!(bytes.starts_with(b"%PDF"), "the fixture serves a PDF");
    assert_eq!(first.size_bytes, bytes.len() as u64);
    assert_eq!(provider_calls(&app, &dig, "get_attachment"), before + 1);

    let second = app.fetch_attachment(&dig.id, &m.id, &aid).await.unwrap();
    assert!(second.cached);
    assert_eq!(second.path, first.path);
    assert_eq!(
        provider_calls(&app, &dig, "get_attachment"),
        before + 1,
        "served from the cache"
    );

    // The row survives; the file going away means a fetch again, not an error.
    std::fs::remove_file(&first.path).unwrap();
    let third = app.fetch_attachment(&dig.id, &m.id, &aid).await.unwrap();
    assert!(!third.cached);
    assert_eq!(provider_calls(&app, &dig, "get_attachment"), before + 2);

    // An attachment the message does not have is not found, not a panic.
    let err = app
        .fetch_attachment(&dig.id, &m.id, "att-nope")
        .await
        .unwrap_err();
    assert_eq!(err.kind, riddle_errors::ErrorKind::NotFound);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_attachment_filename_with_path_separators_is_written_under_a_safe_name() {
    let (app, dig) = booted().await;
    let store = app.stores.dig(&dig.id).unwrap();
    let mut m = an_invoice(&app, &dig);
    m.attachments[0].filename = "../../../escape/.hidden.pdf".into();
    repo::messages::upsert(&store, &m).unwrap();
    let aid = m.attachments[0].provider_id.clone().unwrap();
    let got = app.fetch_attachment(&dig.id, &m.id, &aid).await.unwrap();
    assert_eq!(
        got.filename, "../../../escape/.hidden.pdf",
        "the display name is the message's"
    );
    let path = std::path::Path::new(&got.path);
    assert!(path.starts_with(app.attachment_cache_dir()), "{}", got.path);
    assert_eq!(
        path.file_name().unwrap().to_str().unwrap(),
        safe_filename("../../../escape/.hidden.pdf")
    );
    assert!(!path.file_name().unwrap().to_str().unwrap().contains('/'));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_inline_image_comes_back_as_a_data_uri_of_its_type_and_a_plain_attachment_does_not() {
    let (app, dig) = booted().await;
    let m = an_invoice(&app, &dig);
    let images = app.inline_images(&dig.id, &m.id).await.unwrap();
    let logo_cid = m
        .attachments
        .iter()
        .find(|a| a.mime_type == "image/png")
        .and_then(|a| a.content_id.clone())
        .unwrap();
    assert!(
        images[&logo_cid].starts_with("data:image/png;base64,"),
        "{}",
        &images[&logo_cid][..40]
    );
    assert_eq!(
        images.len(),
        1,
        "the PDF has no content id and is not inline"
    );
    // A `cid:` the message body refers to is what the map is keyed by.
    assert!(m
        .body_html
        .as_deref()
        .unwrap_or("")
        .contains(&format!("cid:{logo_cid}")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eviction_removes_the_least_recently_opened_first_until_under_the_cap() {
    let (app, dig) = booted().await;
    let store = app.stores.dig(&dig.id).unwrap();
    let m = an_invoice(&app, &dig);
    let pdf = m
        .attachments
        .iter()
        .find(|a| a.mime_type == "application/pdf")
        .unwrap()
        .provider_id
        .clone()
        .unwrap();
    let logo = m
        .attachments
        .iter()
        .find(|a| a.mime_type == "image/png")
        .unwrap()
        .provider_id
        .clone()
        .unwrap();
    let a = app.fetch_attachment(&dig.id, &m.id, &pdf).await.unwrap();
    let b = app.fetch_attachment(&dig.id, &m.id, &logo).await.unwrap();
    // Make the PDF the older open.
    store
        .write(|c| {
            c.execute(
                "UPDATE attachment_cache SET last_opened_at = last_opened_at - 1000 WHERE attachment_id = ?1",
                [&pdf],
            )?;
            Ok(())
        })
        .unwrap();
    let total = repo::attachment_cache::total_bytes(&store).unwrap();
    assert_eq!(total, a.size_bytes + b.size_bytes);

    let removed = app.evict_attachment_cache(b.size_bytes).unwrap();
    assert_eq!(removed, 1);
    assert!(!std::path::Path::new(&a.path).exists(), "the PDF went");
    assert!(std::path::Path::new(&b.path).exists(), "the logo stayed");
    assert!(repo::attachment_cache::get(&store, &m.id, &pdf)
        .unwrap()
        .is_none());
    assert!(repo::attachment_cache::get(&store, &m.id, &logo)
        .unwrap()
        .is_some());
    assert_eq!(
        app.evict_attachment_cache(0).unwrap(),
        1,
        "a zero cap empties it"
    );
}

/// The invite card's read (`docs/DAILY_DRIVER_PLAN.md` §10): the calendar
/// part is fetched through the cache and parsed; an invite pasted inline
/// parses too, as the `has_calendar_part` fact counts it; a message with
/// no calendar part is `null`, not an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parse_invite_reads_the_calendar_part_the_inline_invite_and_null_for_the_rest() {
    let (app, dig) = booted().await;
    let store = app.stores.dig(&dig.id).unwrap();
    let ids = repo::messages::ids_since(
        &store,
        &(chrono::Utc::now() - chrono::Duration::days(3650)),
        10_000,
    )
    .unwrap();
    let messages: Vec<Message> = ids
        .iter()
        .filter_map(|id| repo::messages::get(&store, &dig.id, id).unwrap())
        .collect();
    let invited = messages
        .iter()
        .find(|m| m.attachments.iter().any(|a| a.mime_type == "text/calendar"))
        .expect("the fixture has a calendar invitation");
    let before = provider_calls(&app, &dig, "get_attachment");
    let invite = app
        .parse_invite(&dig.id, &invited.id)
        .await
        .unwrap()
        .expect("an invite");
    assert_eq!(invite.method.as_deref(), Some("REQUEST"));
    assert_eq!(invite.summary.as_deref(), Some(invited.subject.as_str()));
    assert_eq!(provider_calls(&app, &dig, "get_attachment"), before + 1);
    // The second read is served from the cache.
    app.parse_invite(&dig.id, &invited.id).await.unwrap();
    assert_eq!(provider_calls(&app, &dig, "get_attachment"), before + 1);

    let mut inline = riddle_mail::fixture::blank_message(dig.id.as_str(), "inline-invite");
    inline.body_text = Some("You are invited.\n\nBEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\nDTSTART:20261201T090000Z\nSUMMARY:Standup\nATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.com\nEND:VEVENT\nEND:VCALENDAR".into());
    repo::messages::upsert(&store, &inline).unwrap();
    let got = app
        .parse_invite(&dig.id, &inline.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.summary.as_deref(), Some("Standup"));
    assert_eq!(got.my_status.as_deref(), Some("ACCEPTED"));

    let plain = messages
        .iter()
        .find(|m| {
            m.attachments.is_empty() && !m.body_text.as_deref().unwrap_or("").contains("VCALENDAR")
        })
        .expect("a message without attachments");
    assert_eq!(app.parse_invite(&dig.id, &plain.id).await.unwrap(), None);
    assert_eq!(
        app.parse_invite(&dig.id, &MessageId::from("nope"))
            .await
            .unwrap_err()
            .kind,
        riddle_errors::ErrorKind::NotFound
    );
}
