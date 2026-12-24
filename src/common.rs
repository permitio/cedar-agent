use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::{Header, Method};
use rocket::shield::Policy;
use rocket::{Data, Request};

/// Keeps the method that the client sent.
///
/// Rocket lets a form name another method in a `_method` field. The agent takes no forms, so a
/// POST stays a POST.
pub(crate) struct RealMethod;

#[rocket::async_trait]
impl Fairing for RealMethod {
    fn info(&self) -> Info {
        Info {
            name: "RealMethod",
            kind: Kind::Request,
        }
    }

    async fn on_request(&self, request: &mut Request<'_>, data: &mut Data<'_>) {
        if !request
            .content_type()
            .is_some_and(|content| content.is_form())
        {
            return;
        }
        let start = data.peek("_method=delete".len()).await;
        let field = start.iter().position(|byte| *byte != b'&').unwrap_or(0);
        if start[field..].starts_with(b"_method=") {
            request.set_method(Method::Post);
        }
    }
}

/// Lets the API pages load and call only the agent that serves them.
#[derive(Default)]
pub(crate) struct ContentSecurityPolicy;

impl Policy for ContentSecurityPolicy {
    const NAME: &'static str = "Content-Security-Policy";

    fn header(&self) -> Header<'static> {
        // Both pages have inline styles, and Swagger UI starts with an inline script.
        Header::new(
            Self::NAME,
            "default-src 'none'; script-src 'self' 'unsafe-inline'; \
             style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'self'",
        )
    }
}
