//! Which host serves which request.
//!
//! league-v4 and champion-mastery-v4 are served per *platform* (`euw1`),
//! account-v1 and match-v5 per *region* (`europe`). Each host also has its own
//! rate limits.

use std::fmt;
use std::str::FromStr;

/// A League server, as the platform routing value Riot's API uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    Br1,
    Eun1,
    Euw1,
    Jp1,
    Kr,
    La1,
    La2,
    Me1,
    Na1,
    Oc1,
    Ru,
    Sg2,
    Tr1,
    Tw2,
    Vn2,
}

/// A regional routing value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Region {
    Americas,
    Asia,
    Europe,
    Sea,
}

/// Every platform, for parsing and tests.
pub const PLATFORMS: [Platform; 15] = [
    Platform::Br1,
    Platform::Eun1,
    Platform::Euw1,
    Platform::Jp1,
    Platform::Kr,
    Platform::La1,
    Platform::La2,
    Platform::Me1,
    Platform::Na1,
    Platform::Oc1,
    Platform::Ru,
    Platform::Sg2,
    Platform::Tr1,
    Platform::Tw2,
    Platform::Vn2,
];

impl Platform {
    /// The routing value, also the first label of the API host name.
    pub fn host(self) -> &'static str {
        match self {
            Self::Br1 => "br1",
            Self::Eun1 => "eun1",
            Self::Euw1 => "euw1",
            Self::Jp1 => "jp1",
            Self::Kr => "kr",
            Self::La1 => "la1",
            Self::La2 => "la2",
            Self::Me1 => "me1",
            Self::Na1 => "na1",
            Self::Oc1 => "oc1",
            Self::Ru => "ru",
            Self::Sg2 => "sg2",
            Self::Tr1 => "tr1",
            Self::Tw2 => "tw2",
            Self::Vn2 => "vn2",
        }
    }

    /// The region match-v5 serves this platform's games from.
    pub fn match_region(self) -> Region {
        match self {
            Self::Br1 | Self::La1 | Self::La2 | Self::Na1 => Region::Americas,
            Self::Jp1 | Self::Kr => Region::Asia,
            Self::Eun1 | Self::Euw1 | Self::Me1 | Self::Ru | Self::Tr1 => Region::Europe,
            Self::Oc1 | Self::Sg2 | Self::Tw2 | Self::Vn2 => Region::Sea,
        }
    }

    /// The region to ask account-v1. Any of them knows every account; the
    /// nearest is fastest. account-v1 has no `sea` host.
    pub fn account_region(self) -> Region {
        match self.match_region() {
            Region::Sea => Region::Asia,
            region => region,
        }
    }

    /// Reads the region the League client reports
    /// (`/riotclient/region-locale`), such as `EUW` or `EUNE`. Also accepts a
    /// platform id such as `EUW1`.
    pub fn from_client_region(region: &str) -> Option<Self> {
        let platform = match region.to_ascii_uppercase().as_str() {
            "BR" => Self::Br1,
            "EUNE" => Self::Eun1,
            "EUW" => Self::Euw1,
            "JP" => Self::Jp1,
            "KR" => Self::Kr,
            "LAN" => Self::La1,
            "LAS" => Self::La2,
            "ME" => Self::Me1,
            "NA" => Self::Na1,
            "OCE" => Self::Oc1,
            "RU" => Self::Ru,
            "SG" | "PH" | "TH" => Self::Sg2,
            "TR" => Self::Tr1,
            "TW" => Self::Tw2,
            "VN" => Self::Vn2,
            _ => return region.parse().ok(),
        };
        Some(platform)
    }
}

impl Region {
    pub fn host(self) -> &'static str {
        match self {
            Self::Americas => "americas",
            Self::Asia => "asia",
            Self::Europe => "europe",
            Self::Sea => "sea",
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.host())
    }
}

impl fmt::Display for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.host())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("unknown League platform {0:?} (expected one like euw1, eun1, na1, kr)")]
pub struct UnknownPlatform(String);

impl FromStr for Platform {
    type Err = UnknownPlatform;

    /// Parses a routing value such as `euw1`, ignoring case. Riot's merged
    /// `ph2` and `th2` servers map to `sg2`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let lower = s.trim().to_ascii_lowercase();
        match lower.as_str() {
            "ph2" | "th2" => Ok(Self::Sg2),
            _ => PLATFORMS
                .into_iter()
                .find(|p| p.host() == lower)
                .ok_or_else(|| UnknownPlatform(s.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_routing_values() {
        for platform in PLATFORMS {
            assert_eq!(platform.host().parse::<Platform>().unwrap(), platform);
            assert_eq!(
                platform
                    .to_string()
                    .to_uppercase()
                    .parse::<Platform>()
                    .unwrap(),
                platform
            );
        }
        assert_eq!(" euw1 ".parse::<Platform>().unwrap(), Platform::Euw1);
        assert_eq!("th2".parse::<Platform>().unwrap(), Platform::Sg2);
        assert!("euw".parse::<Platform>().is_err());
    }

    #[test]
    fn reads_client_regions() {
        assert_eq!(Platform::from_client_region("EUW"), Some(Platform::Euw1));
        assert_eq!(Platform::from_client_region("eune"), Some(Platform::Eun1));
        assert_eq!(Platform::from_client_region("NA"), Some(Platform::Na1));
        assert_eq!(Platform::from_client_region("EUW1"), Some(Platform::Euw1));
        assert_eq!(Platform::from_client_region("PBE"), None);
    }

    #[test]
    fn routes_to_regions() {
        assert_eq!(Platform::Euw1.match_region(), Region::Europe);
        assert_eq!(Platform::Na1.account_region(), Region::Americas);
        assert_eq!(Platform::Kr.match_region(), Region::Asia);
        assert_eq!(Platform::Oc1.match_region(), Region::Sea);
        assert_eq!(Platform::Oc1.account_region(), Region::Asia);
        for platform in PLATFORMS {
            assert_ne!(platform.account_region(), Region::Sea);
        }
    }
}
