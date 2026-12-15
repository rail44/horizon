//! A URL in the parts an HTTP request is given (`guest::fetch`), and
//! where a redirect from it goes.

/// A URL in the parts a request is given.
pub(crate) struct Parts<'a> {
    pub scheme: &'a str,
    pub authority: &'a str,
    /// From its first `/` or `?`, which a `/` is put before.
    pub path: String,
}

impl<'a> Parts<'a> {
    pub fn of(url: &'a str) -> Result<Self, String> {
        let (scheme, rest) = (url.split_once("://")).ok_or_else(|| format!("{url}: no scheme"))?;
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        let path = path.split('#').next().unwrap_or_default();
        Ok(Self {
            scheme,
            authority,
            path: match path.starts_with('/') {
                true => path.to_string(),
                false => format!("/{path}"),
            },
        })
    }

    /// Where a redirect to `location` goes from here: `location` itself
    /// where it is a whole URL, else the place it names on this host.
    pub fn joined(&self, location: &str) -> String {
        let Self {
            scheme, authority, ..
        } = self;
        if location.contains("://") {
            return location.to_string();
        }
        if let Some(rest) = location.strip_prefix("//") {
            return format!("{scheme}://{rest}");
        }
        if location.starts_with('/') {
            return format!("{scheme}://{authority}{location}");
        }
        let path = self.path.split('?').next().unwrap_or_default();
        let directory = &path[..path.rfind('/').map_or(0, |slash| slash + 1)];
        format!("{scheme}://{authority}{directory}{location}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_goes_where_its_location_says() {
        let from = Parts::of("https://a.example/one/two?x=1").unwrap();
        assert_eq!(from.joined("https://b.example/x"), "https://b.example/x");
        assert_eq!(from.joined("//b.example/x"), "https://b.example/x");
        assert_eq!(from.joined("/three"), "https://a.example/three");
        assert_eq!(from.joined("three"), "https://a.example/one/three");
    }

    #[test]
    fn a_url_with_no_path_asks_for_the_root() {
        let parts = Parts::of("https://a.example?x=1#y").unwrap();
        assert_eq!(
            (parts.authority, parts.path.as_str()),
            ("a.example", "/?x=1")
        );
        let parts = Parts::of("https://a.example").unwrap();
        assert_eq!(parts.path, "/");
    }
}
