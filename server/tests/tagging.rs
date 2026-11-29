//! Tags given where Images arrive: the upload's `tags` field and an API
//! Token's Default Tags, and how Rename and Merge reach Default Tags.

mod common;

use axum::http::{Method, StatusCode};
use common::fixtures::png;
use common::{Part, Session, TestApp, TestResponse};
use serde_json::{Value, json};
use time::Duration;

const PASSWORD: &str = "correct horse battery";

async fn app_and_session() -> (TestApp, Session) {
    let app = TestApp::with_password(PASSWORD).await;
    let session = app.login_ok(PASSWORD, false).await;
    (app, session)
}

fn tags(image: &Value) -> Vec<String> {
    image["tags"]
        .as_array()
        .expect("tags")
        .iter()
        .map(|t| t.as_str().unwrap().to_owned())
        .collect()
}

/// The Tags of each stored file in an upload answer, in order.
fn result_tags(res: &TestResponse) -> Vec<Vec<String>> {
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.json()["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| tags(&r["image"]))
        .collect()
}

async fn tags_of(app: &TestApp, session: &Session, image: &Value) -> Vec<String> {
    let res = app
        .get_as(&format!("/api/v1/images/{}", image["id"]), session)
        .await;
    tags(&res.json())
}

/// The Tag list as `name count`, in order.
async fn tag_list(app: &TestApp, session: &Session) -> Vec<String> {
    app.get_as("/api/v1/tags", session).await.json()["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| format!("{} {}", t["name"].as_str().unwrap(), t["count"]))
        .collect()
}

async fn create_token(app: &TestApp, session: &Session, body: Value) -> TestResponse {
    app.request(Method::POST, "/api/v1/tokens", Some(session), Some(body))
        .await
}

/// Creates a token with Default Tags; returns (id, secret).
async fn token_with(app: &TestApp, session: &Session, name: &str, tags: &[&str]) -> (i64, String) {
    let res = create_token(app, session, json!({ "name": name, "default_tags": tags })).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let token = res.json();
    (
        token["id"].as_i64().unwrap(),
        token["secret"].as_str().unwrap().to_owned(),
    )
}

async fn set_default_tags(app: &TestApp, session: &Session, id: i64, tags: Value) -> TestResponse {
    app.request(
        Method::PUT,
        &format!("/api/v1/tokens/{id}"),
        Some(session),
        Some(json!({ "default_tags": tags })),
    )
    .await
}

/// A token's Default Tags as listed.
async fn default_tags(app: &TestApp, session: &Session, id: i64) -> Value {
    let list = app.get_as("/api/v1/tokens", session).await.json();
    list["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .expect("token")["default_tags"]
        .clone()
}

#[tokio::test]
async fn an_upload_can_name_the_tags_of_its_new_images() {
    let (app, session) = app_and_session().await;
    let (a, b, c) = (png(4, 4, "a"), png(4, 4, "b"), png(4, 4, "c"));

    let res = app
        .upload_parts(
            Some(&session),
            None,
            &[
                Part::Text("tags", " Test , blog post,,TEST, "),
                Part::File("a.png", &a),
                Part::File("b.png", &b),
            ],
        )
        .await;
    assert_eq!(
        result_tags(&res),
        [["blog post", "Test"], ["blog post", "Test"]]
    );
    assert_eq!(tag_list(&app, &session).await, ["blog post 2", "Test 2"]);

    // An existing Tag keeps its casing; no `tags` field means no Tags; an
    // empty one too.
    let res = app
        .upload_parts(
            Some(&session),
            None,
            &[Part::Text("tags", "TEST"), Part::File("c.png", &c)],
        )
        .await;
    assert_eq!(result_tags(&res), [["Test"]]);
    let res = app
        .upload_parts(
            Some(&session),
            None,
            &[
                Part::Text("tags", " , "),
                Part::File("d.png", &png(4, 4, "d")),
            ],
        )
        .await;
    assert_eq!(result_tags(&res), [Vec::<String>::new()]);
    let plain = app.upload_ok(&session, "e.png", &png(4, 4, "e")).await;
    assert_eq!(tags(&plain), Vec::<String>::new());
}

#[tokio::test]
async fn tags_fields_add_up_and_apply_to_the_files_after_them() {
    let (app, session) = app_and_session().await;
    let (a, b, c) = (png(4, 4, "a"), png(4, 4, "b"), png(4, 4, "c"));
    let res = app
        .upload_parts(
            Some(&session),
            None,
            &[
                Part::File("a.png", &a),
                Part::Text("tags", "one"),
                Part::File("b.png", &b),
                Part::Text("tags", "two,ONE"),
                Part::Text("other", "ignored"),
                Part::File("c.png", &c),
            ],
        )
        .await;
    assert_eq!(result_tags(&res), [vec![], vec!["one"], vec!["one", "two"]]);
}

#[tokio::test]
async fn an_upload_with_bad_tags_fails_there() {
    let (app, session) = app_and_session().await;
    let a = png(4, 4, "a");

    let res = app
        .upload_parts(
            Some(&session),
            None,
            &[Part::Text("tags", &"x".repeat(51)), Part::File("a.png", &a)],
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "invalid_tag");

    let many = (1..=21)
        .map(|n| format!("t{n}"))
        .collect::<Vec<_>>()
        .join(",");
    let res = app
        .upload_parts(
            Some(&session),
            None,
            &[Part::Text("tags", &many), Part::File("a.png", &a)],
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "too_many_tags");

    // Nothing was stored, and no Tag was made.
    let library = app.get_as("/api/v1/images", &session).await.json();
    assert_eq!(library["total"], 0);
    assert_eq!(tag_list(&app, &session).await, Vec::<String>::new());

    // Twenty is fine.
    let twenty = (1..=20)
        .map(|n| format!("t{n}"))
        .collect::<Vec<_>>()
        .join(",");
    let res = app
        .upload_parts(
            Some(&session),
            None,
            &[Part::Text("tags", &twenty), Part::File("a.png", &a)],
        )
        .await;
    assert_eq!(result_tags(&res)[0].len(), 20);
}

#[tokio::test]
async fn a_duplicate_upload_never_changes_tags() {
    let (app, session) = app_and_session().await;
    let logo = png(4, 4, "logo");
    let first = app
        .upload_parts(
            Some(&session),
            None,
            &[Part::Text("tags", "blog"), Part::File("logo.png", &logo)],
        )
        .await;
    assert_eq!(result_tags(&first), [["blog"]]);
    let image = first.json()["results"][0]["image"].clone();

    let again = app
        .upload_parts(
            Some(&session),
            None,
            &[Part::Text("tags", "test"), Part::File("again.png", &logo)],
        )
        .await;
    assert_eq!(again.json()["results"][0]["duplicate"], true);
    assert_eq!(result_tags(&again), [["blog"]]);
    assert_eq!(tags_of(&app, &session, &image).await, ["blog"]);
    assert_eq!(tag_list(&app, &session).await, ["blog 1"]);

    // Also when the Duplicate Upload Restores the Image from the Trash, and
    // also through a token with Default Tags.
    let (_, secret) = token_with(&app, &session, "tool", &["from-token"]).await;
    app.delete_as(&format!("/api/v1/images/{}", image["id"]), &session)
        .await;
    let restored = app
        .upload_parts(
            None,
            Some(&secret),
            &[Part::Text("tags", "test"), Part::File("x.png", &logo)],
        )
        .await;
    assert_eq!(restored.json()["results"][0]["restored"], true);
    assert_eq!(result_tags(&restored), [["blog"]]);
    assert_eq!(tag_list(&app, &session).await, ["blog 1"]);
}

#[tokio::test]
async fn a_token_puts_its_default_tags_on_what_it_uploads() {
    let (app, session) = app_and_session().await;

    let res = create_token(
        &app,
        &session,
        json!({ "name": "ShareX", "default_tags": [" Screenshot ", "work", "SCREENSHOT"] }),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let token = res.json();
    assert_eq!(token["default_tags"], json!(["Screenshot", "work"]));
    let (id, secret) = (
        token["id"].as_i64().unwrap(),
        token["secret"].as_str().unwrap().to_owned(),
    );
    assert_eq!(
        default_tags(&app, &session, id).await,
        json!(["Screenshot", "work"])
    );
    // Default Tags are names kept with the token, not Tags, until used.
    assert_eq!(tag_list(&app, &session).await, Vec::<String>::new());

    let res = app
        .upload_with_token(&secret, &[("a.png", &png(4, 4, "a"))])
        .await;
    assert_eq!(result_tags(&res), [["Screenshot", "work"]]);

    // The request's own Tags come on top; the same Tag in both is one Tag.
    let res = app
        .upload_parts(
            None,
            Some(&secret),
            &[
                Part::Text("tags", "test,WORK"),
                Part::File("b.png", &png(4, 4, "b")),
            ],
        )
        .await;
    assert_eq!(result_tags(&res), [["Screenshot", "test", "work"]]);

    // A token without them, and the Owner's own uploads, add nothing.
    let (plain_id, plain) = token_with(&app, &session, "plain", &[]).await;
    assert_eq!(default_tags(&app, &session, plain_id).await, json!([]));
    let res = app
        .upload_with_token(&plain, &[("c.png", &png(4, 4, "c"))])
        .await;
    assert_eq!(result_tags(&res), [Vec::<String>::new()]);
    let (_, old_style) = app.create_token_ok(&session, "no field").await;
    let res = app
        .upload_with_token(&old_style, &[("d.png", &png(4, 4, "d"))])
        .await;
    assert_eq!(result_tags(&res), [Vec::<String>::new()]);

    // An existing Tag keeps its casing when a token names it differently.
    let (_, shouting) = token_with(&app, &session, "shouting", &["WORK"]).await;
    let res = app
        .upload_with_token(&shouting, &[("e.png", &png(4, 4, "e"))])
        .await;
    assert_eq!(result_tags(&res), [["work"]]);

    // Default Tags and the request's Tags together can't pass the limit.
    let many = (1..=19)
        .map(|n| format!("t{n}"))
        .collect::<Vec<_>>()
        .join(",");
    let res = app
        .upload_parts(
            None,
            Some(&secret),
            &[
                Part::Text("tags", &many),
                Part::File("f.png", &png(4, 4, "f")),
            ],
        )
        .await;
    assert_eq!(res.error_code(), "too_many_tags");
}

#[tokio::test]
async fn default_tags_can_be_changed_and_only_future_uploads_follow() {
    let (app, session) = app_and_session().await;
    let (id, secret) = token_with(&app, &session, "tool", &["old"]).await;
    let res = app
        .upload_with_token(&secret, &[("a.png", &png(4, 4, "a"))])
        .await;
    let first = res.json()["results"][0]["image"].clone();

    let res = set_default_tags(&app, &session, id, json!(["New", "extra", "new"])).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["default_tags"], json!(["extra", "New"]));
    assert_eq!(res.json()["name"], "tool");
    assert!(res.json()["secret"].is_null());
    assert_eq!(
        default_tags(&app, &session, id).await,
        json!(["extra", "New"])
    );

    let res = app
        .upload_with_token(&secret, &[("b.png", &png(4, 4, "b"))])
        .await;
    assert_eq!(result_tags(&res), [["extra", "New"]]);
    assert_eq!(tags_of(&app, &session, &first).await, ["old"]);

    // Cleared.
    let res = set_default_tags(&app, &session, id, json!([])).await;
    assert_eq!(res.json()["default_tags"], json!([]));
    let res = app
        .upload_with_token(&secret, &[("c.png", &png(4, 4, "c"))])
        .await;
    assert_eq!(result_tags(&res), [Vec::<String>::new()]);

    // Checked like any Tag names.
    let res = set_default_tags(&app, &session, id, json!(["ok", "a,b"])).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "invalid_tag");
    let many: Vec<String> = (1..=21).map(|n| format!("t{n}")).collect();
    let res = set_default_tags(&app, &session, id, json!(many)).await;
    assert_eq!(res.error_code(), "too_many_tags");
    let res = create_token(
        &app,
        &session,
        json!({ "name": "bad", "default_tags": [""] }),
    )
    .await;
    assert_eq!(res.error_code(), "invalid_tag");
    let res = app
        .request(
            Method::PUT,
            &format!("/api/v1/tokens/{id}"),
            Some(&session),
            Some(json!({ "name": "renamed" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(default_tags(&app, &session, id).await, json!([]));

    // Unknown and revoked tokens.
    let res = set_default_tags(&app, &session, 9999, json!(["x"])).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    set_default_tags(&app, &session, id, json!(["kept"])).await;
    let res = app
        .delete_as(&format!("/api/v1/tokens/{id}"), &session)
        .await;
    assert_eq!(res.json()["default_tags"], json!(["kept"]));
    let res = set_default_tags(&app, &session, id, json!(["x"])).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.error_code(), "token_revoked");
    assert_eq!(default_tags(&app, &session, id).await, json!(["kept"]));

    // Only the Owner's session may; the token itself may not.
    let (other, other_secret) = token_with(&app, &session, "other", &["a"]).await;
    let uri = format!("/api/v1/tokens/{other}");
    let body = json!({ "default_tags": [] });
    let res = app
        .request(Method::PUT, &uri, None, Some(body.clone()))
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    let res = app
        .request_with_token(Method::PUT, &uri, &other_secret, Some(body))
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(default_tags(&app, &session, other).await, json!(["a"]));
}

#[tokio::test]
async fn rename_and_merge_reach_the_default_tags_of_tokens() {
    let (app, session) = app_and_session().await;
    let (typo, typo_secret) = token_with(&app, &session, "typo", &["tset", "work"]).await;
    let (both, _) = token_with(&app, &session, "both", &["Tset", "Test"]).await;
    let (unrelated, _) = token_with(&app, &session, "unrelated", &["work"]).await;
    let rename = |body: Value| {
        app.request(
            Method::POST,
            "/api/v1/tags/rename",
            Some(&session),
            Some(body),
        )
    };

    // The Tags exist once Images carry them.
    let res = app
        .upload_with_token(&typo_secret, &[("a.png", &png(4, 4, "a"))])
        .await;
    assert_eq!(result_tags(&res), [["tset", "work"]]);

    // A plain Rename: every token naming the Tag follows; one that named
    // both the old and the new name keeps one.
    let res = rename(json!({ "tag": "tset", "name": "Test" })).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        default_tags(&app, &session, typo).await,
        json!(["Test", "work"])
    );
    assert_eq!(default_tags(&app, &session, both).await, json!(["Test"]));
    assert_eq!(
        default_tags(&app, &session, unrelated).await,
        json!(["work"])
    );
    app.clock.advance(Duration::seconds(1));
    let res = app
        .upload_with_token(&typo_secret, &[("b.png", &png(4, 4, "b"))])
        .await;
    assert_eq!(result_tags(&res), [["Test", "work"]]);
    assert_eq!(tag_list(&app, &session).await, ["Test 2", "work 2"]);

    // A casing-only Rename shows in the Default Tags too.
    rename(json!({ "tag": "test", "name": "TEST" })).await;
    assert_eq!(
        default_tags(&app, &session, typo).await,
        json!(["TEST", "work"])
    );

    // A Merge: `work` goes into `TEST`; the token that had both keeps one.
    let res = rename(json!({ "tag": "work", "name": "test", "merge": true })).await;
    assert_eq!(res.json()["merged"], true);
    assert_eq!(default_tags(&app, &session, typo).await, json!(["TEST"]));
    assert_eq!(
        default_tags(&app, &session, unrelated).await,
        json!(["TEST"])
    );
    let res = app
        .upload_with_token(&typo_secret, &[("c.png", &png(4, 4, "c"))])
        .await;
    assert_eq!(result_tags(&res), [["TEST"]]);
    assert_eq!(tag_list(&app, &session).await, ["TEST 3"]);
}
