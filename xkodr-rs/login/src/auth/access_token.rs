const PERSONAL_ACCESS_TOKEN_PREFIX: &str = "at-";

pub(super) enum XkodrAccessToken<'a> {
    PersonalAccessToken(&'a str),
    AgentIdentityJwt(&'a str),
}

pub(super) fn classify_xkodr_access_token(access_token: &str) -> XkodrAccessToken<'_> {
    if access_token.starts_with(PERSONAL_ACCESS_TOKEN_PREFIX) {
        XkodrAccessToken::PersonalAccessToken(access_token)
    } else {
        XkodrAccessToken::AgentIdentityJwt(access_token)
    }
}
