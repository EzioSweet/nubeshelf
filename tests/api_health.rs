use actix_web::http::header;
use actix_web::{App, test, web::Data};
use nubeshelf::build_app_state;

#[actix_web::test]
async fn health_ok() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = Data::new(build_app_state(dir.path()).expect("build app state"));
    let app = test::init_service(
        App::new().configure(move |cfg| nubeshelf::configure_app(cfg, state.clone())),
    )
    .await;
    let req = test::TestRequest::get().uri("/api/health").to_request();
    let resp = test::call_service(&app, req).await;
    assert!(resp.status().is_success());
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/json"
    );
    let body = test::read_body(resp).await;
    assert_eq!(body, "{\"ok\":true}");
}
