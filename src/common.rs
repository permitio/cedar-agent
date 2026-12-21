use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::{ContentType, Header};
use rocket::{Data, Request};

pub(crate) struct DefaultContentType;

#[rocket::async_trait]
impl Fairing for DefaultContentType {
    fn info(&self) -> Info {
        Info {
            name: "DefaultContentType",
            kind: Kind::Request,
        }
    }

    async fn on_request(&self, req: &mut Request<'_>, _data: &mut Data<'_>) {
        let accepts_json = req.headers().get_one("Accept").is_none_or(|values| {
            values.split(',').any(|entry| {
                let Ok(content) = entry.trim().parse::<ContentType>() else {
                    return true;
                };
                (content.top() == "*" && (content.sub() == "*" || content.sub() == "json"))
                    || (content.top() == "application" && content.sub() == "*")
            })
        });
        if accepts_json {
            req.replace_header(Header::new("Accept", "application/json"));
        }
    }
}
