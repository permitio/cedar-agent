use revolt_rocket_okapi::gen::OpenApiGenerator;
use revolt_rocket_okapi::revolt_okapi::openapi3::{MediaType, RefOr, Response, Responses};

use crate::errors::response::ErrorResponse;

pub fn responses(gen: &mut OpenApiGenerator) -> Responses {
    let mut responses = Responses::default();
    for (code, title) in [
        ("400", "Invalid request"),
        ("401", "Unauthorized"),
        ("404", "Resource not found"),
        ("409", "ID already in use"),
        ("413", "Request body over the size limit"),
        ("422", "JSON of another shape than expected"),
        ("500", "Internal error"),
    ] {
        let mut response = Response {
            description: title.to_owned(),
            ..Response::default()
        };
        response.content.insert(
            "application/json".to_owned(),
            MediaType {
                schema: Some(gen.json_schema::<ErrorResponse>()),
                ..MediaType::default()
            },
        );
        responses
            .responses
            .insert(code.to_owned(), RefOr::Object(response));
    }
    responses
}
