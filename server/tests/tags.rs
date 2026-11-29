//! Tags on an Image: adding and removing, the name rules, the Tag list, a
//! Tag's lifetime, and Tags around the Trash.

mod common;

use axum::http::{Method, StatusCode};
use common::fixtures::png;
use common::{Session, TestApp, TestResponse};
use serde_json::{Value, json};
use time::Duration;

const PASSWORD: &str = "correct horse battery";

async fn app_and_session() -> (TestApp, Session) {
    let app = TestApp::with_password(PASSWORD).await;
    let session = app.login_ok(PASSWORD, false).await;
    (app, session)
}

/// Uploads a distinct PNG and returns its id.
async fn upload(app: &TestApp, session: &Session, salt: &str) -> i64 {
    let image = app
        .upload_ok(session, &format!("{salt}.png"), &png(4, 4, salt))
        .await;
    image["id"].as_i64().unwrap()
}

async fn add(app: &TestApp, session: &Session, image: i64, tag: &str) -> TestResponse {
    app.request(
        Method::POST,
        &format!("/api/v1/images/{image}/tags"),
        Some(session),
        Some(json!({ "tag": tag })),
    )
    .await
}

/// Adds a Tag, asserting success, and returns the Image's Tags.
async fn add_ok(app: &TestApp, session: &Session, image: i64, tag: &str) -> Vec<String> {
    let res = add(app, session, image, tag).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    tags(&res.json())
}

/// Removes a Tag; `tag` is used in the URL as given (percent-encode it).
async fn remove(app: &TestApp, session: &Session, image: i64, tag: &str) -> TestResponse {
    app.delete_as(&format!("/api/v1/images/{image}/tags/{tag}"), session)
        .await
}

fn tags(image: &Value) -> Vec<String> {
    image["tags"]
        .as_array()
        .expect("tags")
        .iter()
        .map(|t| t.as_str().unwrap().to_owned())
        .collect()
}

async fn detail(app: &TestApp, session: &Session, image: i64) -> Value {
    let res = app
        .get_as(&format!("/api/v1/images/{image}"), session)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.json()
}

async fn tags_of(app: &TestApp, session: &Session, image: i64) -> Vec<String> {
    tags(&detail(app, session, image).await)
}

/// The Tag list as (`name count` in order, untagged count).
async fn tag_list(app: &TestApp, session: &Session) -> (Vec<String>, i64) {
    let res = app.get_as("/api/v1/tags", session).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let body = res.json();
    let tags = body["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| format!("{} {}", t["name"].as_str().unwrap(), t["count"]))
        .collect();
    (tags, body["untagged_count"].as_i64().unwrap())
}

async fn trash(app: &TestApp, session: &Session, image: i64) {
    let res = app
        .delete_as(&format!("/api/v1/images/{image}"), session)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
}

async fn restore(app: &TestApp, session: &Session, image: i64) -> Value {
    let res = app
        .request(
            Method::POST,
            "/api/v1/trash/restore",
            Some(session),
            Some(json!({ "ids": [image] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.json()["images"][0].clone()
}

async fn delete_permanently(app: &TestApp, session: &Session, image: i64) {
    let res = app
        .delete_as(&format!("/api/v1/trash/{image}"), session)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
}

#[tokio::test]
async fn a_new_image_has_no_tags_and_tags_can_be_added_and_removed() {
    let (app, session) = app_and_session().await;
    let cat = upload(&app, &session, "cat").await;
    assert_eq!(tags_of(&app, &session, cat).await, Vec::<String>::new());

    assert_eq!(add_ok(&app, &session, cat, "test").await, ["test"]);
    // Several Tags, listed alphabetically ignoring case.
    assert_eq!(add_ok(&app, &session, cat, "Blog").await, ["Blog", "test"]);
    assert_eq!(
        add_ok(&app, &session, cat, "album").await,
        ["album", "Blog", "test"]
    );
    assert_eq!(
        tags_of(&app, &session, cat).await,
        ["album", "Blog", "test"]
    );

    let res = remove(&app, &session, cat, "Blog").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(tags(&res.json()), ["album", "test"]);
    assert_eq!(tags_of(&app, &session, cat).await, ["album", "test"]);
}

#[tokio::test]
async fn every_image_view_carries_the_tags() {
    let (app, session) = app_and_session().await;
    let cat = upload(&app, &session, "cat").await;
    let dog = upload(&app, &session, "dog").await;
    add_ok(&app, &session, cat, "pets").await;
    add_ok(&app, &session, dog, "pets").await;
    add_ok(&app, &session, dog, "dogs").await;

    let library = app.get_as("/api/v1/images", &session).await.json();
    let listed: Vec<(i64, Vec<String>)> = library["images"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["id"].as_i64().unwrap(), tags(i)))
        .collect();
    assert!(listed.contains(&(cat, vec!["pets".into()])));
    assert!(listed.contains(&(dog, vec!["dogs".into(), "pets".into()])));

    // A Duplicate Upload answers the existing Image, Tags included.
    let again = app
        .upload_ok(&session, "again.png", &png(4, 4, "dog"))
        .await;
    assert_eq!(tags(&again), ["dogs", "pets"]);

    trash(&app, &session, dog).await;
    let trashed = app.get_as("/api/v1/trash", &session).await.json();
    assert_eq!(tags(&trashed["images"][0]), ["dogs", "pets"]);
}

#[tokio::test]
async fn a_tag_is_the_same_in_any_letter_case_and_keeps_its_first_casing() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    let b = upload(&app, &session, "b").await;
    let c = upload(&app, &session, "c").await;

    assert_eq!(add_ok(&app, &session, a, "Test").await, ["Test"]);
    // The existing casing wins, whatever is typed later.
    assert_eq!(add_ok(&app, &session, b, "TEST").await, ["Test"]);
    assert_eq!(add_ok(&app, &session, c, "  test ").await, ["Test"]);
    assert_eq!(tag_list(&app, &session).await, (vec!["Test 3".into()], 0));

    // Also for letters outside ASCII, and for scripts without case.
    // (Names sort by code point, so "Ärger" comes after "Test".)
    assert_eq!(add_ok(&app, &session, a, "Ärger").await, ["Test", "Ärger"]);
    assert_eq!(add_ok(&app, &session, b, "ÄRGER").await, ["Test", "Ärger"]);
    assert_eq!(
        add_ok(&app, &session, a, "截图").await,
        ["Test", "Ärger", "截图"]
    );
    assert_eq!(
        add_ok(&app, &session, b, "截图").await,
        ["Test", "Ärger", "截图"]
    );

    // Removing works in any casing too.
    let res = remove(&app, &session, a, "tEsT").await;
    assert_eq!(tags(&res.json()), ["Ärger", "截图"]);
    // "ärger", percent-encoded.
    let res = remove(&app, &session, a, "%C3%A4rger").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(tags(&res.json()), ["截图"]);
}

#[tokio::test]
async fn tag_names_are_cleaned_up_and_checked() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    let b = upload(&app, &session, "b").await;

    // Surrounding whitespace goes; runs inside become one space.
    assert_eq!(
        add_ok(&app, &session, a, "  blog \t  post\n").await,
        ["blog post"]
    );
    assert_eq!(add_ok(&app, &session, b, "Blog Post").await, ["blog post"]);

    // Spaces, slashes and other punctuation are fine; the URL encodes them.
    assert_eq!(
        add_ok(&app, &session, a, "2026/11 trip?").await,
        ["2026/11 trip?", "blog post"]
    );
    let res = remove(&app, &session, a, "2026%2F11%20trip%3F").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(tags(&res.json()), ["blog post"]);

    for bad in ["", "   ", "a,b", ",", "tab\u{0}null"] {
        let res = add(&app, &session, a, bad).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{bad:?}");
        assert_eq!(res.error_code(), "invalid_tag", "{bad:?}");
    }

    // 50 characters (not bytes) is the limit.
    let fifty = "标".repeat(50);
    assert_eq!(add_ok(&app, &session, b, &fifty).await.len(), 2);
    let res = add(&app, &session, b, &"标".repeat(51)).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "invalid_tag");

    // A body without `tag` is a plain bad request.
    let res = app
        .request(
            Method::POST,
            &format!("/api/v1/images/{a}/tags"),
            Some(&session),
            Some(json!({ "name": "x" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    assert_eq!(tags_of(&app, &session, a).await, ["blog post"]);
}

#[tokio::test]
async fn an_image_carries_at_most_twenty_tags() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    for n in 1..=20 {
        add_ok(&app, &session, a, &format!("tag {n:02}")).await;
    }
    let res = add(&app, &session, a, "one too many").await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "too_many_tags");
    assert_eq!(tags_of(&app, &session, a).await.len(), 20);
    // The refused Tag was not left behind: it takes the casing given next.
    let b = upload(&app, &session, "b").await;
    assert_eq!(
        add_ok(&app, &session, b, "One Too Many").await,
        ["One Too Many"]
    );

    // A Tag it already carries is still fine, and room opens up again.
    assert_eq!(add_ok(&app, &session, a, "TAG 07").await.len(), 20);
    remove(&app, &session, a, "tag%2001").await;
    assert_eq!(add_ok(&app, &session, a, "one too many").await.len(), 20);
}

#[tokio::test]
async fn adding_twice_is_harmless_and_removing_what_is_not_there_is_not_found() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    let b = upload(&app, &session, "b").await;

    assert_eq!(add_ok(&app, &session, a, "test").await, ["test"]);
    assert_eq!(add_ok(&app, &session, a, "test").await, ["test"]);
    assert_eq!(add_ok(&app, &session, a, "Test").await, ["test"]);
    assert_eq!(tag_list(&app, &session).await, (vec!["test 1".into()], 1));

    // A Tag that exists, but not on this Image.
    let res = remove(&app, &session, b, "test").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    // A Tag that does not exist, and a name no Tag can have.
    for missing in ["nope", "a,b"] {
        let res = remove(&app, &session, a, missing).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{missing}");
    }
    assert_eq!(tags_of(&app, &session, a).await, ["test"]);

    // Unknown Images.
    for image in ["9999", "abc"] {
        let res = app
            .request(
                Method::POST,
                &format!("/api/v1/images/{image}/tags"),
                Some(&session),
                Some(json!({ "tag": "Ghost" })),
            )
            .await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{image}");
        let res = app
            .delete_as(&format!("/api/v1/images/{image}/tags/test"), &session)
            .await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{image}");
    }
    // The Tag for the unknown Image was never made.
    assert_eq!(add_ok(&app, &session, b, "ghost").await, ["ghost"]);
}

#[tokio::test]
async fn the_tag_list_counts_library_images_most_used_first() {
    let (app, session) = app_and_session().await;
    assert_eq!(tag_list(&app, &session).await, (vec![], 0));

    let a = upload(&app, &session, "a").await;
    let b = upload(&app, &session, "b").await;
    let c = upload(&app, &session, "c").await;
    let d = upload(&app, &session, "d").await;
    assert_eq!(tag_list(&app, &session).await, (vec![], 4));

    for image in [a, b, c] {
        add_ok(&app, &session, image, "test").await;
    }
    add_ok(&app, &session, a, "Zebra").await;
    add_ok(&app, &session, b, "apple").await;
    // By count, then alphabetically ignoring case.
    assert_eq!(
        tag_list(&app, &session).await,
        (vec!["test 3".into(), "apple 1".into(), "Zebra 1".into()], 1)
    );

    // Trashed Images are counted neither for a Tag nor as untagged.
    trash(&app, &session, a).await;
    trash(&app, &session, d).await;
    assert_eq!(
        tag_list(&app, &session).await,
        (vec!["test 2".into(), "apple 1".into()], 0)
    );
    restore(&app, &session, a).await;
    assert_eq!(
        tag_list(&app, &session).await,
        (vec!["test 3".into(), "apple 1".into(), "Zebra 1".into()], 0)
    );
}

#[tokio::test]
async fn a_tag_stops_existing_when_no_image_carries_it() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    let b = upload(&app, &session, "b").await;

    add_ok(&app, &session, a, "Draft").await;
    add_ok(&app, &session, b, "Draft").await;
    remove(&app, &session, a, "draft").await;
    // Still carried by one Image: the casing stays.
    assert_eq!(add_ok(&app, &session, a, "DRAFT").await, ["Draft"]);

    remove(&app, &session, a, "draft").await;
    remove(&app, &session, b, "draft").await;
    assert_eq!(tag_list(&app, &session).await, (vec![], 2));
    // Gone, so the next casing given is a new Tag's.
    assert_eq!(add_ok(&app, &session, a, "DRAFT").await, ["DRAFT"]);
}

#[tokio::test]
async fn a_tag_goes_with_its_last_image_on_permanent_delete() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    let b = upload(&app, &session, "b").await;
    let c = upload(&app, &session, "c").await;
    add_ok(&app, &session, a, "Old").await;
    add_ok(&app, &session, b, "Old").await;
    add_ok(&app, &session, a, "Shared").await;
    add_ok(&app, &session, c, "Shared").await;

    // In the Trash the Images still carry it, so the Tag exists.
    trash(&app, &session, a).await;
    trash(&app, &session, b).await;
    assert_eq!(tag_list(&app, &session).await, (vec!["Shared 1".into()], 0));
    delete_permanently(&app, &session, a).await;
    assert_eq!(add_ok(&app, &session, c, "OLD").await, ["Old", "Shared"]);
    remove(&app, &session, c, "old").await;

    // The last Image carrying it is Permanently Deleted: the Tag is gone,
    // while a Tag another Image carries stays.
    delete_permanently(&app, &session, b).await;
    assert_eq!(add_ok(&app, &session, c, "OLD").await, ["OLD", "Shared"]);
    assert_eq!(
        tag_list(&app, &session).await,
        (vec!["OLD 1".into(), "Shared 1".into()], 0)
    );
}

#[tokio::test]
async fn a_tag_goes_with_its_last_image_on_the_automatic_purge() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    let b = upload(&app, &session, "b").await;
    add_ok(&app, &session, a, "Temp").await;
    trash(&app, &session, a).await;

    app.clock.advance(Duration::days(29));
    assert_eq!(app.purge_trash().await, 0);
    let session2 = app.login_ok(PASSWORD, false).await;
    assert_eq!(add_ok(&app, &session2, b, "TEMP").await, ["Temp"]);
    remove(&app, &session2, b, "temp").await;

    app.clock.advance(Duration::days(1));
    assert_eq!(app.purge_trash().await, 1);
    let session3 = app.login_ok(PASSWORD, false).await;
    assert_eq!(add_ok(&app, &session3, b, "TEMP").await, ["TEMP"]);
}

#[tokio::test]
async fn a_trashed_image_keeps_its_tags_and_they_cannot_be_changed_until_restored() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    add_ok(&app, &session, a, "keep").await;
    add_ok(&app, &session, a, "also").await;
    trash(&app, &session, a).await;

    assert_eq!(tags_of(&app, &session, a).await, ["also", "keep"]);
    let res = add(&app, &session, a, "new").await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.error_code(), "image_in_trash");
    // Also for a Tag it already carries.
    let res = add(&app, &session, a, "keep").await;
    assert_eq!(res.error_code(), "image_in_trash");
    let res = remove(&app, &session, a, "keep").await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.error_code(), "image_in_trash");
    assert_eq!(tags_of(&app, &session, a).await, ["also", "keep"]);

    let restored = restore(&app, &session, a).await;
    assert_eq!(tags(&restored), ["also", "keep"]);
    assert_eq!(
        add_ok(&app, &session, a, "new").await,
        ["also", "keep", "new"]
    );
}

#[tokio::test]
async fn tag_endpoints_require_a_session() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    add_ok(&app, &session, a, "test").await;
    let (_, secret) = app.create_token_ok(&session, "tool").await;

    let calls = [
        (Method::GET, "/api/v1/tags".to_owned(), None),
        (
            Method::POST,
            format!("/api/v1/images/{a}/tags"),
            Some(json!({ "tag": "x" })),
        ),
        (
            Method::DELETE,
            format!("/api/v1/images/{a}/tags/test"),
            None,
        ),
    ];
    for (method, uri, body) in calls {
        let res = app.request(method.clone(), &uri, None, body.clone()).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        let res = app
            .request_with_token(method.clone(), &uri, &secret, body)
            .await;
        assert_eq!(
            res.status,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} (token)"
        );
    }
    assert_eq!(tags_of(&app, &session, a).await, ["test"]);
}

// ---------------------------------------------------------------------------
// The Library filter

/// The ids on a Library page for this query string, and `total`.
async fn library(app: &TestApp, session: &Session, query: &str) -> (Vec<i64>, i64) {
    let res = app
        .get_as(&format!("/api/v1/images?{query}"), session)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{query}: {}", res.text());
    let body = res.json();
    let ids = body["images"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    (ids, body["total"].as_i64().unwrap())
}

/// Uploads a PNG with this filename a second after the last one, so the
/// Library order (newest first) is the reverse upload order.
async fn upload_named(app: &TestApp, session: &Session, filename: &str) -> i64 {
    app.clock.advance(Duration::seconds(1));
    let image = app.upload_ok(session, filename, &png(4, 4, filename)).await;
    image["id"].as_i64().unwrap()
}

#[tokio::test]
async fn the_library_can_be_filtered_by_tag_or_untagged_and_combined_with_search() {
    let (app, session) = app_and_session().await;
    let cat = upload_named(&app, &session, "cat.png").await;
    let dog = upload_named(&app, &session, "dog.png").await;
    let cow = upload_named(&app, &session, "cow.png").await;
    let test_shot = upload_named(&app, &session, "test-shot.png").await;
    add_ok(&app, &session, cat, "Pets").await;
    add_ok(&app, &session, dog, "Pets").await;
    add_ok(&app, &session, dog, "test").await;

    assert_eq!(
        library(&app, &session, "").await,
        (vec![test_shot, cow, dog, cat], 4)
    );
    // By Tag, in any casing.
    assert_eq!(
        library(&app, &session, "tag=Pets").await,
        (vec![dog, cat], 2)
    );
    assert_eq!(
        library(&app, &session, "tag=pets").await,
        (vec![dog, cat], 2)
    );
    assert_eq!(library(&app, &session, "tag=test").await, (vec![dog], 1));
    assert_eq!(
        library(&app, &session, "untagged=true").await,
        (vec![test_shot, cow], 2)
    );
    assert_eq!(
        library(&app, &session, "untagged=false").await.1,
        4,
        "untagged=false is no filter"
    );

    // With a search, both must match.
    assert_eq!(
        library(&app, &session, "tag=pets&q=dog").await,
        (vec![dog], 1)
    );
    assert_eq!(library(&app, &session, "tag=pets&q=cow").await, (vec![], 0));
    assert_eq!(
        library(&app, &session, "untagged=true&q=co").await,
        (vec![cow], 1)
    );
    // The search looks at Paths and filenames, never at Tag names.
    assert_eq!(
        library(&app, &session, "q=test").await,
        (vec![test_shot], 1)
    );
    assert_eq!(library(&app, &session, "q=pets").await, (vec![], 0));

    // A Tag no Image carries, or a name no Tag can have: an empty page.
    for unknown in ["tag=nope", "tag=a%2Cb", "tag=", "tag=%20"] {
        assert_eq!(
            library(&app, &session, unknown).await,
            (vec![], 0),
            "{unknown}"
        );
    }
    // Both at once makes no sense.
    let res = app
        .get_as("/api/v1/images?tag=pets&untagged=true", &session)
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    // Paging counts the filtered Images.
    let res = app
        .get_as("/api/v1/images?tag=pets&per_page=1&page=2", &session)
        .await
        .json();
    assert_eq!(res["images"][0]["id"], cat);
    assert_eq!(
        (res["total"].clone(), res["pages"].clone()),
        (json!(2), json!(2))
    );
    // The Library totals stay those of the whole Library.
    assert_eq!(res["stats"]["image_count"], 4);

    // Trashed Images are never listed.
    trash(&app, &session, dog).await;
    assert_eq!(library(&app, &session, "tag=pets").await, (vec![cat], 1));
    assert_eq!(library(&app, &session, "tag=test").await, (vec![], 0));
}

// ---------------------------------------------------------------------------
// Bulk Add Tag / Remove Tag, and deleting by filter

async fn bulk(app: &TestApp, session: &Session, action: &str, body: Value) -> TestResponse {
    app.request(
        Method::POST,
        &format!("/api/v1/tags/{action}"),
        Some(session),
        Some(body),
    )
    .await
}

async fn bulk_ok(app: &TestApp, session: &Session, action: &str, body: Value) -> i64 {
    let res = bulk(app, session, action, body).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.json()["changed"].as_i64().unwrap()
}

#[tokio::test]
async fn a_tag_can_be_added_to_and_removed_from_several_images_by_id() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    let b = upload(&app, &session, "b").await;
    let c = upload(&app, &session, "c").await;
    let gone = upload(&app, &session, "gone").await;
    add_ok(&app, &session, a, "Batch").await;
    add_ok(&app, &session, gone, "other").await;
    trash(&app, &session, gone).await;

    // `a` carries it already (and keeps the casing); the trashed Image is
    // left alone.
    let changed = bulk_ok(
        &app,
        &session,
        "add",
        json!({ "tag": "batch", "ids": [a, b, c, gone, b] }),
    )
    .await;
    assert_eq!(changed, 2);
    for image in [a, b, c] {
        assert_eq!(tags_of(&app, &session, image).await, ["Batch"]);
    }
    assert_eq!(tags_of(&app, &session, gone).await, ["other"]);
    assert_eq!(tag_list(&app, &session).await, (vec!["Batch 3".into()], 0));

    // Removing: Images that don't carry it are simply unchanged.
    add_ok(&app, &session, a, "keep").await;
    let changed = bulk_ok(
        &app,
        &session,
        "remove",
        json!({ "tag": "BATCH", "ids": [a, b] }),
    )
    .await;
    assert_eq!(changed, 2);
    assert_eq!(
        bulk_ok(
            &app,
            &session,
            "remove",
            json!({ "tag": "batch", "ids": [a, b] })
        )
        .await,
        0
    );
    assert_eq!(tags_of(&app, &session, a).await, ["keep"]);
    assert_eq!(tags_of(&app, &session, c).await, ["Batch"]);

    // Removing a Tag from every Image that carries it ends the Tag.
    assert_eq!(
        bulk_ok(
            &app,
            &session,
            "remove",
            json!({ "tag": "batch", "ids": [c] })
        )
        .await,
        1
    );
    assert_eq!(tag_list(&app, &session).await, (vec!["keep 1".into()], 2));
    assert_eq!(add_ok(&app, &session, c, "BATCH").await, ["BATCH"]);

    // A trashed Image's Tags stay, also on remove.
    assert_eq!(
        bulk_ok(
            &app,
            &session,
            "remove",
            json!({ "tag": "other", "ids": [gone] })
        )
        .await,
        0
    );
    assert_eq!(tags_of(&app, &session, gone).await, ["other"]);
}

#[tokio::test]
async fn bulk_tagging_is_all_or_nothing_and_checks_its_input() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    let full = upload(&app, &session, "full").await;
    for n in 1..=20 {
        add_ok(&app, &session, full, &format!("t{n}")).await;
    }

    let res = bulk(
        &app,
        &session,
        "add",
        json!({ "tag": "Extra", "ids": [a, full] }),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.error_code(), "too_many_tags");
    assert_eq!(tags_of(&app, &session, a).await, Vec::<String>::new());
    // ...and the Tag was not left behind.
    assert_eq!(add_ok(&app, &session, a, "extra").await, ["extra"]);
    // A Tag the full Image carries already is fine.
    assert_eq!(
        bulk_ok(
            &app,
            &session,
            "add",
            json!({ "tag": "t1", "ids": [a, full] })
        )
        .await,
        1
    );

    for action in ["add", "remove"] {
        let bad = [
            (
                json!({ "tag": "x", "ids": [a, 9999] }),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                json!({ "tag": "x", "ids": [] }),
                StatusCode::BAD_REQUEST,
                "bad_request",
            ),
            (
                json!({ "tag": "a,b", "ids": [a] }),
                StatusCode::BAD_REQUEST,
                "invalid_tag",
            ),
            (
                json!({ "tag": "x" }),
                StatusCode::BAD_REQUEST,
                "bad_request",
            ),
            (
                json!({ "tag": "x", "ids": [a], "filter": { "q": "a" } }),
                StatusCode::BAD_REQUEST,
                "bad_request",
            ),
            // Never the whole Library.
            (
                json!({ "tag": "x", "filter": {} }),
                StatusCode::BAD_REQUEST,
                "bad_request",
            ),
            (
                json!({ "tag": "x", "filter": { "q": "  " } }),
                StatusCode::BAD_REQUEST,
                "bad_request",
            ),
            (
                json!({ "tag": "x", "filter": { "untagged": false } }),
                StatusCode::BAD_REQUEST,
                "bad_request",
            ),
            (
                json!({ "tag": "x", "filter": { "tag": "t1", "untagged": true } }),
                StatusCode::BAD_REQUEST,
                "bad_request",
            ),
        ];
        for (body, status, code) in bad {
            let res = bulk(&app, &session, action, body.clone()).await;
            assert_eq!(res.status, status, "{action} {body}");
            assert_eq!(res.error_code(), code, "{action} {body}");
        }
    }
    assert_eq!(tags_of(&app, &session, a).await, ["extra", "t1"]);
}

#[tokio::test]
async fn a_tag_can_be_added_and_removed_for_everything_a_filter_matches() {
    let (app, session) = app_and_session().await;
    let cat = upload_named(&app, &session, "cat.png").await;
    let dog = upload_named(&app, &session, "dog.png").await;
    let cow = upload_named(&app, &session, "cow.png").await;
    let old = upload_named(&app, &session, "old-dog.png").await;
    trash(&app, &session, old).await;

    // By search.
    let changed = bulk_ok(
        &app,
        &session,
        "add",
        json!({ "tag": "Dogs", "filter": { "q": "dog" } }),
    )
    .await;
    assert_eq!(changed, 1, "the trashed match is left alone");
    assert_eq!(tags_of(&app, &session, dog).await, ["Dogs"]);
    assert_eq!(tags_of(&app, &session, old).await, Vec::<String>::new());

    // Untagged.
    let changed = bulk_ok(
        &app,
        &session,
        "add",
        json!({ "tag": "todo", "filter": { "untagged": true } }),
    )
    .await;
    assert_eq!(changed, 2);
    assert_eq!(
        library(&app, &session, "tag=todo").await,
        (vec![cow, cat], 2)
    );

    // By Tag, to add another and to remove itself; and Tag plus search.
    assert_eq!(
        bulk_ok(
            &app,
            &session,
            "add",
            json!({ "tag": "farm", "filter": { "tag": "TODO", "q": "cow" } })
        )
        .await,
        1
    );
    assert_eq!(tags_of(&app, &session, cow).await, ["farm", "todo"]);
    assert_eq!(
        bulk_ok(
            &app,
            &session,
            "remove",
            json!({ "tag": "todo", "filter": { "tag": "todo" } })
        )
        .await,
        2
    );
    assert_eq!(
        tag_list(&app, &session).await,
        (vec!["Dogs 1".into(), "farm 1".into()], 1)
    );
    // Nothing matches: nothing changes, and no Tag is made.
    assert_eq!(
        bulk_ok(
            &app,
            &session,
            "add",
            json!({ "tag": "Ghost", "filter": { "tag": "nope" } })
        )
        .await,
        0
    );
    assert_eq!(add_ok(&app, &session, cat, "ghost").await, ["ghost"]);
}

#[tokio::test]
async fn everything_a_filter_matches_can_be_deleted_and_restored() {
    let (app, session) = app_and_session().await;
    let mut tests = Vec::new();
    for n in 0..5 {
        let id = upload_named(&app, &session, &format!("shot-{n}.png")).await;
        add_ok(&app, &session, id, "test").await;
        tests.push(id);
    }
    let keep = upload_named(&app, &session, "logo.png").await;
    add_ok(&app, &session, keep, "blog").await;
    let plain = upload_named(&app, &session, "plain.png").await;

    let post = |body: Value| app.request(Method::POST, "/api/v1/trash", Some(&session), Some(body));

    // Never the whole Library, and not ids and a filter together.
    for body in [
        json!({ "filter": {} }),
        json!({ "filter": { "q": "" } }),
        json!({}),
        json!({ "ids": [keep], "filter": { "tag": "test" } }),
    ] {
        let res = post(body.clone()).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(library(&app, &session, "").await.1, 7);

    // Tag plus search first: only what matches both.
    let res = post(json!({ "filter": { "tag": "test", "q": "shot-4" } })).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["images"].as_array().unwrap().len(), 1);
    assert_eq!(res.json()["images"][0]["id"], tests[4]);

    // The whole Tag: more than a page's worth is fine, and the answer names
    // every Image so they can be Restored.
    let res = post(json!({ "filter": { "tag": "TEST" } })).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let trashed: Vec<i64> = res.json()["images"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            assert!(!i["trashed_at"].is_null());
            i["id"].as_i64().unwrap()
        })
        .collect();
    assert_eq!(trashed, [tests[3], tests[2], tests[1], tests[0]]);
    assert_eq!(library(&app, &session, "").await, (vec![plain, keep], 2));
    assert_eq!(tag_list(&app, &session).await, (vec!["blog 1".into()], 1));

    // Nothing left to match: an empty answer.
    let res = post(json!({ "filter": { "tag": "test" } })).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["images"], json!([]));

    // Undo: Restore by the ids answered; the Tags are intact.
    let res = app
        .request(
            Method::POST,
            "/api/v1/trash/restore",
            Some(&session),
            Some(json!({ "ids": trashed })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(library(&app, &session, "tag=test").await.1, 4);

    // By search alone, and untagged.
    let res = post(json!({ "filter": { "q": "logo" } })).await;
    assert_eq!(res.json()["images"][0]["id"], keep);
    let res = post(json!({ "filter": { "untagged": true } })).await;
    assert_eq!(res.json()["images"][0]["id"], plain);
    assert_eq!(library(&app, &session, "").await.1, 4);
}

// ---------------------------------------------------------------------------
// Rename and Merge

async fn rename(app: &TestApp, session: &Session, body: Value) -> TestResponse {
    app.request(
        Method::POST,
        "/api/v1/tags/rename",
        Some(session),
        Some(body),
    )
    .await
}

#[tokio::test]
async fn a_tag_can_be_renamed_on_every_image_at_once() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    let b = upload(&app, &session, "b").await;
    let gone = upload(&app, &session, "gone").await;
    for image in [a, b, gone] {
        add_ok(&app, &session, image, "tset").await;
    }
    add_ok(&app, &session, a, "other").await;
    trash(&app, &session, gone).await;

    let res = rename(&app, &session, json!({ "tag": "TSET", "name": " Test " })).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(
        res.json(),
        json!({ "name": "Test", "count": 2, "merged": false })
    );
    assert_eq!(tags_of(&app, &session, a).await, ["other", "Test"]);
    assert_eq!(tags_of(&app, &session, b).await, ["Test"]);
    assert_eq!(library(&app, &session, "tag=test").await.1, 2);
    assert_eq!(library(&app, &session, "tag=tset").await.1, 0);
    // Trashed Images follow, so Restore does not bring the old name back.
    assert_eq!(tags(&restore(&app, &session, gone).await), ["Test"]);

    // Only the casing.
    let res = rename(&app, &session, json!({ "tag": "test", "name": "TEST" })).await;
    assert_eq!(
        res.json(),
        json!({ "name": "TEST", "count": 3, "merged": false })
    );
    assert_eq!(tags_of(&app, &session, b).await, ["TEST"]);
    // To the very same name: nothing changes.
    let res = rename(&app, &session, json!({ "tag": "TEST", "name": "TEST" })).await;
    assert_eq!(res.status, StatusCode::OK);

    // What can't be renamed.
    let res = rename(&app, &session, json!({ "tag": "nope", "name": "x" })).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = rename(&app, &session, json!({ "tag": "a,b", "name": "x" })).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    for bad in ["", "a,b", &"x".repeat(51)] {
        let res = rename(&app, &session, json!({ "tag": "test", "name": bad })).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(res.error_code(), "invalid_tag", "{bad}");
    }
    let res = rename(&app, &session, json!({ "tag": "test" })).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(tags_of(&app, &session, a).await, ["other", "TEST"]);
}

#[tokio::test]
async fn renaming_to_an_existing_tag_merges_only_when_asked() {
    let (app, session) = app_and_session().await;
    let both = upload(&app, &session, "both").await;
    let typo = upload(&app, &session, "typo").await;
    let right = upload(&app, &session, "right").await;
    let gone = upload(&app, &session, "gone").await;
    add_ok(&app, &session, both, "tset").await;
    add_ok(&app, &session, both, "Test").await;
    add_ok(&app, &session, typo, "tset").await;
    add_ok(&app, &session, right, "Test").await;
    add_ok(&app, &session, gone, "tset").await;
    trash(&app, &session, gone).await;

    // Without `merge`: refused, saying what is there, and nothing changes.
    let res = rename(&app, &session, json!({ "tag": "tset", "name": "TEST" })).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.error_code(), "tag_exists");
    assert_eq!(res.json()["error"]["name"], "Test");
    assert_eq!(res.json()["error"]["count"], 2);
    let res = rename(
        &app,
        &session,
        json!({ "tag": "tset", "name": "test", "merge": false }),
    )
    .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(
        tag_list(&app, &session).await,
        (vec!["Test 2".into(), "tset 2".into()], 0)
    );

    let res = rename(
        &app,
        &session,
        json!({ "tag": "tset", "name": "TEST", "merge": true }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    // The Tag merged into keeps its casing.
    assert_eq!(
        res.json(),
        json!({ "name": "Test", "count": 3, "merged": true })
    );
    for image in [both, typo, right] {
        assert_eq!(tags_of(&app, &session, image).await, ["Test"]);
    }
    assert_eq!(tag_list(&app, &session).await, (vec!["Test 3".into()], 0));
    assert_eq!(tags(&restore(&app, &session, gone).await), ["Test"]);

    // The merged Tag is gone: its name is free, in a new casing.
    let res = rename(&app, &session, json!({ "tag": "tset", "name": "x" })).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(add_ok(&app, &session, typo, "TSET").await, ["Test", "TSET"]);

    // `merge` on a plain rename is harmless.
    let res = rename(
        &app,
        &session,
        json!({ "tag": "TSET", "name": "typo", "merge": true }),
    )
    .await;
    assert_eq!(
        res.json(),
        json!({ "name": "typo", "count": 1, "merged": false })
    );
}

#[tokio::test]
async fn bulk_and_rename_endpoints_require_a_session() {
    let (app, session) = app_and_session().await;
    let a = upload(&app, &session, "a").await;
    add_ok(&app, &session, a, "test").await;
    let (_, secret) = app.create_token_ok(&session, "tool").await;

    let calls = [
        ("/api/v1/tags/add", json!({ "tag": "x", "ids": [a] })),
        ("/api/v1/tags/remove", json!({ "tag": "test", "ids": [a] })),
        ("/api/v1/tags/rename", json!({ "tag": "test", "name": "x" })),
        ("/api/v1/trash", json!({ "filter": { "tag": "test" } })),
    ];
    for (uri, body) in calls {
        let res = app
            .request(Method::POST, uri, None, Some(body.clone()))
            .await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{uri}");
        let res = app
            .request_with_token(Method::POST, uri, &secret, Some(body))
            .await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{uri} (token)");
    }
    assert_eq!(tags_of(&app, &session, a).await, ["test"]);
    assert_eq!(library(&app, &session, "").await.1, 1);
}
