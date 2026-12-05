//! web: the schedule form.

mod common;

use common::*;
use serde_json::json;

async fn owner() -> (App, reqwest::Client, String) {
    let app = start(Options::default()).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    (app, c, csrf)
}

#[tokio::test]
async fn timezone_list_has_no_preselection() {
    let (app, c, _) = owner().await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let i = html.find(r#"name="tz""#).expect("timezone select");
    let select = &html[i..i + html[i..].find("</select>").unwrap()];
    assert!(select.contains(r#"value="Europe/Berlin""#));
    assert!(select.contains(r#"value="America/New_York""#));
    assert!(
        select.matches("<option").count() > 300,
        "the full IANA list"
    );
    // Only the empty placeholder is selected; no zone is guessed.
    let selected: Vec<&str> = select
        .split("<option")
        .filter(|o| o.contains("selected"))
        .collect();
    assert_eq!(selected.len(), 1, "{selected:?}");
    assert!(selected[0].contains(r#"value="""#), "{selected:?}");
    // The time field starts empty too.
    let t = &html[html.find(r#"name="time_of_day""#).unwrap()..];
    assert!(
        !t[..t.find('>').unwrap()].contains("value="),
        "time preselected"
    );
}

/// Save and Unset share one button row, so they keep its gap whether
/// side by side or wrapped (owner report, 2026-12-02).
#[tokio::test]
async fn schedule_buttons_share_one_row() {
    let (app, c, _) = owner().await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains(
        r#"<div class="row"><button class="primary" type="submit">Save schedule</button><button type="submit" form="s-unset">Unset schedule</button></div>"#
    ));
    assert!(html.contains(r#"<form id="s-unset" data-api="/api/schedule""#));
}

#[tokio::test]
async fn set_and_unset_schedule() {
    let (app, c, csrf) = owner().await;
    let (s, v) = api(&app, &c, &csrf, "/api/schedule", json!({ "expected_rev": 0, "time_of_day": "03:30", "tz": "Europe/Berlin", "enabled": true })).await;
    assert_eq!(s, 200, "{v}");
    let (_, html) = page(&app, &c, "/").await;
    assert!(html.contains("daily 03:30 Europe/Berlin"), "{html}");
    // 2026-10-22 03:30 Berlin (CEST) has passed at the test clock's 10:00 UTC.
    assert!(html.contains("next 2026-10-23 01:30 UTC"), "{html}");
    // Stale revision.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/schedule",
        json!({ "expected_rev": 0, "unset": true }),
    )
    .await;
    assert_eq!(s, 409);
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/schedule",
        json!({ "expected_rev": 1, "unset": true }),
    )
    .await;
    assert_eq!(s, 200);
    let (_, html) = page(&app, &c, "/").await;
    assert!(html.contains("Schedule: <b>not set</b>"));
}

#[tokio::test]
async fn schedule_rejects_bad_input() {
    let (app, c, csrf) = owner().await;
    for body in [
        json!({ "expected_rev": 0, "time_of_day": "03:30", "tz": "", "enabled": true }),
        json!({ "expected_rev": 0, "time_of_day": "03:30", "tz": "CEST", "enabled": true }),
        json!({ "expected_rev": 0, "time_of_day": "25:00", "tz": "UTC", "enabled": true }),
        json!({ "expected_rev": 0, "time_of_day": "", "tz": "UTC", "enabled": true }),
    ] {
        let (s, v) = api(&app, &c, &csrf, "/api/schedule", body.clone()).await;
        assert_eq!(s, 422, "{body} {v}");
    }
    assert!(matches!(
        app.store.schedule().unwrap(),
        ud_store::Schedule::Unset { .. }
    ));
}
