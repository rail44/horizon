//! A URL in the parts an HTTP request is given (`guest::fetch`), and
//! where a redirect from it goes.

use url::Url;

/// A URL in the parts a request is given.
pub(crate) struct Parts {
    url: Url,
    /// Lower case, as the URL is read.
    pub scheme: String,
    /// Its host, and its port where it names one.
    pub authority: String,
    /// Its path, and its query where it has one: never its fragment.
    pub path: String,
}

impl Parts {
    pub fn of(url: &str) -> Result<Self, String> {
        let url = Url::parse(url).map_err(|error| format!("{url}: {error}"))?;
        let host = url.host_str().ok_or_else(|| format!("{url}: no host"))?;
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        let path = match url.query() {
            Some(query) => format!("{}?{query}", url.path()),
            None => url.path().to_string(),
        };
        Ok(Self {
            scheme: url.scheme().to_string(),
            authority,
            path,
            url,
        })
    }

    /// Where a redirect to `location` goes from here, resolved as a
    /// reference against this URL.
    pub fn joined(&self, location: &str) -> Result<String, String> {
        (self.url.join(location))
            .map(String::from)
            .map_err(|error| format!("{location}: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_goes_where_its_location_says() {
        let from = Parts::of("https://a.example/one/two?x=1").unwrap();
        let joined = |location| from.joined(location).unwrap();
        assert_eq!(joined("https://b.example/x"), "https://b.example/x");
        assert_eq!(joined("HTTPS://b.example/x"), "https://b.example/x");
        assert_eq!(joined("//b.example/x"), "https://b.example/x");
        assert_eq!(joined("/three"), "https://a.example/three");
        assert_eq!(joined("three"), "https://a.example/one/three");
        assert_eq!(joined("../three"), "https://a.example/three");
        assert_eq!(joined("?page=2"), "https://a.example/one/two?page=2");
        assert_eq!(
            joined("/login?next=https://c.example/x"),
            "https://a.example/login?next=https://c.example/x"
        );
        assert_eq!(joined("/a b"), "https://a.example/a%20b");
    }

    #[test]
    fn a_url_is_in_the_parts_a_request_is_given() {
        let parts = Parts::of("HTTPS://a.example:8443?x=1#y").unwrap();
        assert_eq!(
            (
                parts.scheme.as_str(),
                parts.authority.as_str(),
                parts.path.as_str()
            ),
            ("https", "a.example:8443", "/?x=1")
        );
        let parts = Parts::of("https://a.example").unwrap();
        assert_eq!(parts.path, "/");
        assert!(Parts::of("/no/scheme").is_err());
    }
}
