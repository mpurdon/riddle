//! GitHub pack v5: a failed Actions run replaces the earlier failures of
//! the same workflow and branch, whatever the commit. A scheduled job
//! failing on one commit had raised a Find per run, 42 open at once
//! (2 Dec 2026); now the newest failure is the one open Find, and a failure
//! on another branch is its own.

use riddle_core::*;
use riddle_store::repo;
use serde_json::json;

mod common;

fn run_failed(dig: &DigId, pid: &str, subject: &str, hours_ago: i64) -> Message {
    let mut m = riddle_mail::fixture::blank_message(dig.as_str(), pid);
    m.from = Address::new("notifications@github.com", Some("GitHub"));
    m.to = vec![Address::new("me@gmail.com", None)];
    m.subject = subject.into();
    m.body_text = Some("The run failed. View the workflow run for details.".into());
    m.has_body = true;
    m.date = chrono::SubsecRound::trunc_subsecs(
        chrono::Utc::now() - chrono::Duration::hours(hours_ago),
        3,
    );
    // Each run is its own check suite, so its own thread root.
    m.headers.message_id = Some(format!("<example/app/check-suites/{pid}@github.com>"));
    m.headers.authentication = AuthenticationResults {
        spf: AuthVerdict::Pass,
        dkim: AuthVerdict::Pass,
        dmarc: AuthVerdict::Pass,
    };
    m
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failing_ci_job_is_one_open_find_across_runs_and_commits_and_each_branch_its_own() {
    let (app, ops) = common::boot_scripted(true, |_| {}).await;
    let dig =
        common::fixture_dig_synced(&app, &ops, "Personal", "me@gmail.com", 7, 5, json!({})).await;
    app.runtime
        .invoke_as_user(
            "install_pack",
            json!({ "packId": "developer-github", "status": "active", "replace": true }),
        )
        .await
        .unwrap();
    let store = app.stores.dig(&dig.id).unwrap();
    for m in [
        run_failed(
            &dig.id,
            "run1",
            "[example/app] Run failed: CI - main (3d2846f)",
            5,
        ),
        run_failed(
            &dig.id,
            "run2",
            "[example/app] Run failed: CI - main (3d2846f)",
            4,
        ),
        run_failed(
            &dig.id,
            "run3",
            "[example/app] Run failed: CI - main (a91c0be)",
            3,
        ),
        run_failed(
            &dig.id,
            "rel1",
            "[example/app] Run failed: CI - release (a91c0be)",
            2,
        ),
    ] {
        repo::messages::upsert(&store, &m).unwrap();
    }
    app.sift_pass(&dig, 100, None).await.unwrap();

    let index = app.stores.index();
    let find_of = |pid: &str| {
        repo::finds::for_message(&index, &MessageId::for_provider(&dig.id, pid))
            .unwrap()
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("{pid} raised a Find"))
    };
    for pid in ["run1", "run2"] {
        let f = find_of(pid);
        assert_eq!(f.find_type, FindType::Do);
        assert_eq!(
            f.status,
            FindStatus::Superseded,
            "{pid}: an older run of main"
        );
    }
    assert_eq!(
        find_of("run3").status,
        FindStatus::Open,
        "the newest run of main"
    );
    assert_eq!(
        find_of("rel1").status,
        FindStatus::Open,
        "another branch is its own series"
    );
}
