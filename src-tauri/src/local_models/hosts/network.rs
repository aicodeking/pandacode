use super::*;

pub(in crate::local_models) struct Endpoint {
    pub url: Url,
    pub scope: EndpointScope,
    pub warning: Option<String>,
}

impl Endpoint {
    pub(super) fn is_external_name(&self) -> bool {
        self.scope == EndpointScope::External && self.url.domain().is_some()
    }

    pub(super) fn set_scope(&mut self, scope: EndpointScope) {
        self.scope = scope;
        self.warning = (scope == EndpointScope::External && self.url.scheme() == "http")
            .then(|| "Plain HTTP sends prompts without encryption. External hosts require HTTPS to use an API key.".into());
    }
}

pub(in crate::local_models) fn validate_endpoint_url(raw: &str) -> Result<Endpoint> {
    let raw = raw.trim();
    if raw.len() > 1024 || raw.chars().any(char::is_control) || raw.contains('\\') {
        return Err("Enter a valid HTTP or HTTPS endpoint.".into());
    }
    let url = Url::parse(raw).map_err(|_| "Enter a full HTTP or HTTPS endpoint URL.")?;
    if !matches!(url.scheme(), "http" | "https")
        || raw.split_once("://").is_none_or(|(_, tail)| {
            tail.split('/')
                .next()
                .is_some_and(|authority| authority.contains('@'))
        })
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
    {
        return Err(
            "Use an HTTP or HTTPS endpoint without credentials, query parameters or a fragment."
                .into(),
        );
    }
    let hostname = url.host_str().ok_or("Enter an endpoint host.")?;
    let name = hostname.trim_end_matches('.').to_ascii_lowercase();
    let scope = if let Ok(ip) = name.trim_matches(['[', ']']).parse::<IpAddr>() {
        classify_ip(ip)?
    } else if matches!(
        name.as_str(),
        "metadata"
            | "metadata.google"
            | "metadata.google.internal"
            | "instance-data"
            | "instance-data.ec2.internal"
    ) || name.ends_with(".metadata.google.internal")
    {
        return Err("Cloud metadata endpoints are blocked.".into());
    } else if name == "localhost" {
        EndpointScope::Loopback
    } else if !name.contains('.') || [".lan", ".local", ".home.arpa", ".localdomain", ".internal", ".home", ".ts.net"]
        .iter().any(|suffix| name.ends_with(suffix))
    {
        EndpointScope::Lan
    } else {
        EndpointScope::External
    };
    let mut endpoint = Endpoint { url, scope, warning: None };
    endpoint.set_scope(scope);
    Ok(endpoint)
}

pub(super) fn classify_ip(ip: IpAddr) -> Result<EndpointScope> {
    classify_dns_address(ip)?.ok_or_else(|| "Link-local endpoints must use a private LAN address.".into())
}

fn embedded_ipv4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let [a, b, c, d, e, f, _, _] = ip.segments();
    let bytes = ip.octets();
    if [a, b, c, d, e, f] == [0x64, 0xff9b, 0, 0, 0, 0]
        || bytes[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0]
    {
        Some(Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]))
    } else if a == 0x2002 {
        Some(Ipv4Addr::new(bytes[2], bytes[3], bytes[4], bytes[5]))
    } else {
        ip.to_ipv4_mapped()
    }
}

fn is_reserved_tunnel_address(ip: Ipv4Addr) -> bool {
    ip.is_documentation() || matches!(ip.octets(),
        [198, 18 | 19, _, _] | [192, 0, 0, _] | [192, 88, 99, _]
    )
}

// None denotes a non-metadata link-local address, which is only skippable when
// pinning DNS answers for a LAN-scoped host.
fn classify_dns_address(ip: IpAddr) -> Result<Option<EndpointScope>> {
    if let IpAddr::V6(v6) = ip {
        let segments = v6.segments();
        if segments[..2] == [0x2001, 0] {
            let octets = v6.octets();
            let server = Ipv4Addr::from(<[u8; 4]>::try_from(&octets[4..8]).unwrap());
            let client = Ipv4Addr::from(!u32::from_be_bytes(octets[12..16].try_into().unwrap()));
            if [server, client].into_iter().all(|ip| {
                !is_reserved_tunnel_address(ip)
                    && classify_dns_address(ip.into()) == Ok(Some(EndpointScope::External))
            }) {
                return Ok(Some(EndpointScope::External));
            }
            return Err("Teredo endpoints must encode public IPv4 addresses.".into());
        }
        if segments[0] & 0xffc0 == 0xfec0 {
            return Err("Deprecated IPv6 site-local endpoints are blocked.".into());
        }
        if segments[..3] == [0x64, 0xff9b, 1] {
            // RFC 6052 permits several layouts within the RFC 8215 reservation.
            // Reject ambiguous addresses if any layout could reach a prohibited target.
            let octets = v6.octets();
            for positions in [[6, 7, 9, 10], [7, 9, 10, 11], [9, 10, 11, 12], [12, 13, 14, 15]] {
                let candidate = Ipv4Addr::from(positions.map(|i| octets[i]));
                if is_reserved_tunnel_address(candidate)
                    || !matches!(classify_dns_address(candidate.into())?,
                        Some(EndpointScope::Lan | EndpointScope::External))
                {
                    return Err("Local NAT64 endpoints must encode usable LAN or public IPv4 addresses.".into());
                }
            }
            return Ok(Some(EndpointScope::Lan));
        }
        if let Some(mapped) = embedded_ipv4(v6) {
            return classify_dns_address(mapped.into());
        }
        if v6 == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)
            || v6 == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x23)
            || v6 == Ipv6Addr::new(0xfd20, 0xce, 0, 0, 0, 0, 0, 0x254)
            || v6
                .to_ipv4()
                .is_some_and(|address| !address.is_unspecified() && v6 != Ipv6Addr::LOCALHOST)
        {
            return Err("Cloud metadata and IPv4-compatible IPv6 endpoints are blocked.".into());
        }
    }
    if ip.is_unspecified() || ip.is_multicast() {
        return Err("Enter a unicast endpoint address.".into());
    }
    if ip.is_loopback() {
        return Ok(Some(EndpointScope::Loopback));
    }
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            if matches!(ip.octets(), [169, 254, 169, 254] | [169, 254, 170, 2] | [169, 254, 170, 23]
                | [100, 100, 100, 200] | [168, 63, 129, 16])
                || a == 0
                || a >= 240
            {
                Err("Cloud metadata and reserved IPv4 endpoints are blocked.".into())
            } else if ip.is_link_local() {
                Ok(None)
            } else if ip.is_private() || (a == 100 && (64..=127).contains(&b)) {
                Ok(Some(EndpointScope::Lan))
            } else {
                Ok(Some(EndpointScope::External))
            }
        }
        IpAddr::V6(ip) if ip.is_unique_local() => {
            Ok(Some(EndpointScope::Lan))
        }
        IpAddr::V6(ip) if ip.is_unicast_link_local() => Ok(None),
        IpAddr::V6(_) => Ok(Some(EndpointScope::External)),
    }
}

pub(super) async fn lookup_addrs(endpoint: &Endpoint) -> Result<Vec<SocketAddr>> {
    let name = endpoint.url.host_str().ok_or("Missing host name.")?;
    let port = endpoint.url.port_or_known_default().ok_or("Missing endpoint port.")?;
    if endpoint.scope == EndpointScope::Loopback {
        return Ok(vec![(Ipv4Addr::LOCALHOST, port).into(), (Ipv6Addr::LOCALHOST, port).into()]);
    }
    Ok(tokio::time::timeout(PROBE_TIMEOUT, tokio::net::lookup_host((name, port)))
        .await.map_err(|_| "Endpoint name lookup timed out.")?
        .map_err(|_| "Could not look up the endpoint name.")?.collect())
}

pub(super) fn pin_addresses(endpoint: &mut Endpoint, addresses: Vec<SocketAddr>, classify_new_host: bool) -> Result<Vec<SocketAddr>> {
    if addresses.is_empty() {
        return Err("The endpoint did not resolve to an address.".into());
    }
    // Classify every answer first. An unsafe address is always a refusal, even
    // if DNS also returned a valid answer.
    let answers = addresses.into_iter().map(|address| classify_dns_address(address.ip()).map(|scope| (address, scope)))
        .collect::<Result<Vec<_>>>()?;
    if classify_new_host && endpoint.is_external_name() && answers.iter().all(|(_, scope)| *scope == Some(EndpointScope::Lan)) {
        endpoint.set_scope(EndpointScope::Lan);
    }
    let mut pinned = Vec::new();
    for (address, scope) in answers {
        if scope == Some(endpoint.scope) {
            pinned.push(address);
        } else if !(endpoint.scope == EndpointScope::Lan && endpoint.url.domain().is_some()
            && (scope.is_none() || scope == Some(EndpointScope::External)
                && matches!(address.ip(), IpAddr::V6(ip) if embedded_ipv4(ip).is_none())))
        {
            return Err("The endpoint resolved to an address outside its configured network scope. Use the LAN IP directly if intended.".into());
        }
    }
    if pinned.is_empty() {
        return Err("The endpoint no longer resolves within its configured network scope.".into());
    }
    Ok(pinned)
}
