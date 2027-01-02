//! The front end, compiled into the binary so the image is a single file.

use axum::Router;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::routing::get;

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JAVASCRIPT: &str = "text/javascript; charset=utf-8";
const SVG: &str = "image/svg+xml";

macro_rules! assets {
    ($($route:literal => $file:literal as $content_type:expr),+ $(,)?) => {
        [$(($route, $content_type, include_str!(concat!("../../static/", $file)))),+]
    };
}

const ASSETS: [(&str, &str, &str); 7] = assets![
    "/" => "index.html" as HTML,
    "/style.css" => "style.css" as CSS,
    "/app.js" => "app.js" as JAVASCRIPT,
    "/views.js" => "views.js" as JAVASCRIPT,
    "/charts.js" => "charts.js" as JAVASCRIPT,
    "/format.js" => "format.js" as JAVASCRIPT,
    "/favicon.svg" => "favicon.svg" as SVG,
];

pub fn router() -> Router {
    ASSETS.into_iter().fold(Router::new(), |router, (route, content_type, body)| {
        // Names carry no version, so browsers must revalidate after a deployment.
        let headers = [(CONTENT_TYPE, content_type), (CACHE_CONTROL, "no-cache")];
        router.route(route, get(move || async move { (headers, body) }))
    })
}
