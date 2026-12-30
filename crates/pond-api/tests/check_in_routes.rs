//! `/me/check-ins` over HTTP: a member's plan, answers and trends are theirs, on their own phone.

#[path = "support/two_members.rs"]
mod two_members;

use axum::http::{Method, StatusCode};
use chrono::{Duration, NaiveDate, Utc};
use serde_json::{json, Value};
use two_members::{call, get, pond, Pond, EMMANUEL, JERRY};

const NOTE: &str = "knee hurts on the stairs";

async fn answered(pond: &Pond, token: &str, body: Value) -> Value {
    let (status, kept) = call(pond, token, Method::POST, "/me/check-ins", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    kept
}

async fn today(pond: &Pond) -> NaiveDate {
    let read = get(pond, JERRY, "/me/check-ins").await;
    read["today"]["date"].as_str().unwrap().parse().unwrap()
}

fn plan(on: bool) -> Value {
    json!({"on": on, "every": "week", "at": "20:30", "days": [4, 1, 4], "questions": ["mood", "sleep"]})
}

#[tokio::test]
async fn check_ins_are_off_until_the_member_turns_them_on() {
    let pond = pond(false).await;
    assert_eq!(get(&pond, JERRY, "/me/hub").await["check_ins"], true);
    let fresh = get(&pond, JERRY, "/me/check-ins").await;
    assert_eq!(
        fresh["plan"],
        json!({"on": false, "every": "day", "at": "20:00", "days": [],
               "questions": ["sleep", "energy", "mood", "pain"], "next_at": null})
    );
    assert_eq!(fresh["today"]["entry"], Value::Null);
    assert_eq!(
        (&fresh["entries"], &fresh["week"]),
        (&json!([]), &json!([]))
    );

    let uri = "/me/check-ins/plan";
    let (status, saved) = call(&pond, JERRY, Method::PUT, uri, Some(plan(true))).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["days"], json!([1, 4]));
    assert_eq!(saved["questions"], json!(["sleep", "mood"]));
    let next: chrono::DateTime<Utc> = saved["next_at"].as_str().unwrap().parse().unwrap();
    assert!(next > Utc::now() && next <= Utc::now() + Duration::days(7));
    assert_eq!(get(&pond, JERRY, "/me/check-ins").await["plan"], saved);
    assert_eq!(
        get(&pond, EMMANUEL, "/me/check-ins").await["plan"]["on"],
        false
    );

    let (_, off) = call(&pond, JERRY, Method::PUT, uri, Some(plan(false))).await;
    assert_eq!((&off["on"], &off["next_at"]), (&json!(false), &Value::Null));
}

#[tokio::test]
async fn a_plan_that_can_never_be_asked_is_refused() {
    let pond = pond(false).await;
    for (field, bad) in [
        ("every", json!("month")),
        ("at", json!("25:00")),
        ("days", json!([])),
        ("days", json!([8])),
        ("questions", json!([])),
        ("questions", json!(["weight"])),
    ] {
        let mut body = plan(true);
        body[field] = bad;
        let (status, said) =
            call(&pond, JERRY, Method::PUT, "/me/check-ins/plan", Some(body)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}: {said}");
    }
    assert_eq!(
        get(&pond, JERRY, "/me/check-ins").await["plan"]["on"],
        false
    );
}

#[tokio::test]
async fn answers_are_kept_once_a_day_and_read_back_as_trends() {
    let pond = pond(false).await;
    let today = today(&pond).await;
    let yesterday = today - Duration::days(1);
    let first = answered(&pond, JERRY, json!({"answers": {"sleep": 2}, "note": NOTE})).await;
    let again = answered(&pond, JERRY, json!({"answers": {"sleep": 4, "mood": 3}})).await;
    assert_eq!((&again["id"], &again["note"]), (&first["id"], &Value::Null));
    assert!(again.get("profile_id").is_none());
    let before = json!({"asked_on": yesterday, "answers": {"sleep": 5}, "note": NOTE});
    let before = answered(&pond, JERRY, before).await;

    let read = get(&pond, JERRY, "/me/check-ins").await;
    assert_eq!(read["today"]["entry"], again);
    assert_eq!(
        read["yesterday"],
        json!({"date": yesterday, "entry": before})
    );
    let sleep = &read["week"][0];
    assert_eq!(
        (&sleep["question"], &sleep["average"]),
        (&json!("sleep"), &json!(4.5))
    );
    assert_eq!(sleep["days"], json!([[yesterday, 5], [today, 4]]));
    assert!(!read["week"].to_string().contains(NOTE));

    for refused in [
        json!({"answers": {"sleep": 6}}),
        json!({"answers": {"sleep": 0}}),
        json!({"answers": {"weight": 3}}),
        json!({"answers": {}, "note": "  "}),
        json!({"note": "a".repeat(501)}),
        json!({"asked_on": today + Duration::days(1), "answers": {"sleep": 3}}),
        json!({"asked_on": today - Duration::days(2), "answers": {"sleep": 3}}),
    ] {
        let (status, said) = call(&pond, JERRY, Method::POST, "/me/check-ins", Some(refused)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
    }
    assert_eq!(
        get(&pond, JERRY, "/me/check-ins").await["today"]["entry"],
        again
    );
}

#[tokio::test]
async fn one_member_never_reads_or_deletes_anothers_check_ins() {
    let pond = pond(false).await;
    let mine = answered(&pond, JERRY, json!({"answers": {"mood": 1}, "note": NOTE})).await;
    answered(&pond, EMMANUEL, json!({"answers": {"mood": 5}})).await;
    let theirs = get(&pond, EMMANUEL, "/me/check-ins").await;
    assert_eq!(theirs["today"]["entry"]["answers"], json!({"mood": 5}));
    assert!(!theirs.to_string().contains(NOTE));

    let uri = format!("/me/check-ins/{}", mine["id"].as_str().unwrap());
    let (status, _) = call(&pond, EMMANUEL, Method::DELETE, &uri, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&pond, EMMANUEL, Method::DELETE, "/me/check-ins", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        get(&pond, EMMANUEL, "/me/check-ins").await["today"]["entry"],
        Value::Null
    );
    assert_eq!(
        get(&pond, JERRY, "/me/check-ins").await["today"]["entry"],
        mine
    );

    let (status, _) = call(&pond, JERRY, Method::DELETE, &uri, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&pond, JERRY, Method::DELETE, &uri, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Every check-in route, asked by `token`, is refused with `reason`.
async fn refused_everywhere(pond: &Pond, token: &str, reason: &str) {
    for (method, uri, body) in [
        (Method::GET, "/me/check-ins", None),
        (Method::PUT, "/me/check-ins/plan", Some(plan(true))),
        (
            Method::POST,
            "/me/check-ins",
            Some(json!({"answers": {"mood": 3}})),
        ),
        (Method::DELETE, "/me/check-ins", None),
        (Method::DELETE, "/me/check-ins/any", None),
    ] {
        let (status, said) = call(pond, token, method.clone(), uri, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{method} {uri}: {said}");
        assert_eq!(said["reason"], reason, "{said}");
    }
}

/// A guest's phone is paired and linked to nobody. The other `/me` routes give it the only
/// member's lists; these must not.
#[tokio::test]
async fn an_unlinked_phone_is_refused_even_where_one_member_lives_alone() {
    let pond = pond(false).await;
    let mine = answered(&pond, JERRY, json!({"answers": {"mood": 1}, "note": NOTE})).await;
    sqlx::query("UPDATE devices SET profile_id = NULL WHERE profile_id = ?")
        .bind(&pond.emmanuel)
        .execute(&pond.pool)
        .await
        .unwrap();
    pond.profiles.delete(&pond.emmanuel).await.unwrap();
    let (status, said) = call(&pond, EMMANUEL, Method::GET, "/me/todos", None).await;
    assert_eq!(status, StatusCode::OK, "the only member's: {said}");
    refused_everywhere(&pond, EMMANUEL, "not_linked").await;
    assert_eq!(
        get(&pond, JERRY, "/me/check-ins").await["today"]["entry"],
        mine
    );
}

/// A dashboard can be linked to a member and still hang in the hall.
#[tokio::test]
async fn a_members_dashboard_is_not_their_phone() {
    let pond = pond(false).await;
    sqlx::query("UPDATE devices SET device_type = 'desktop' WHERE profile_id = ?")
        .bind(&pond.jerry)
        .execute(&pond.pool)
        .await
        .unwrap();
    refused_everywhere(&pond, JERRY, "not_a_phone").await;
}
