use http::StatusCode;
use xkodr_api::ApiError;
use xkodr_protocol::error::XkodrErr;

pub(super) const BEDROCK_EXPIRED_SIGNATURE_MESSAGE: &str = concat!(
    "Amazon Bedrock rejected the request because its AWS signature has expired. ",
    "Refresh your AWS credentials and retry. If `AWS_BEARER_TOKEN_BEDROCK` is set, ",
    "update or unset it, then restart Xkodr",
);

pub(super) fn map_api_error(error: ApiError) -> XkodrErr {
    let mut error = xkodr_api::map_api_error(error);
    if let XkodrErr::UnexpectedStatus(response) = &mut error
        && response.status == StatusCode::UNAUTHORIZED
        && response.body.contains("Signature expired:")
    {
        response.user_message = Some(BEDROCK_EXPIRED_SIGNATURE_MESSAGE.to_string());
    }
    error
}
