use actix_web::{http::header, test, App};
#[actix_web::test]
async fn health_ok() {
    let app = test::init_service(App::new().configure(one_go::configure_app)).await;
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
