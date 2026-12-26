//! Place names for GPS positions, offline: the nearest city with more than
//! 15,000 people, from a bundled GeoNames list (CC BY 4.0). The districts of
//! a large city are in the list too, under the city's name.

use std::collections::HashMap;
use std::sync::LazyLock;

static DATA: &str = include_str!("../data/places.tsv");

/// Farther than this from any listed city, a position has no place name.
const MAX_KM: f64 = 60.0;

struct City {
    lat: f32,
    lon: f32,
    name: &'static str,
    country: &'static str,
    region: &'static str,
}

struct Places {
    cities: Vec<City>,
    /// Cities by one-degree cell.
    grid: HashMap<(i16, i16), Vec<u32>>,
    countries: HashMap<&'static str, &'static str>,
    regions: HashMap<(&'static str, &'static str), &'static str>,
}

static PLACES: LazyLock<Places> = LazyLock::new(|| {
    let mut p = Places { cities: Vec::new(), grid: HashMap::new(), countries: HashMap::new(), regions: HashMap::new() };
    let mut section = "";
    for line in DATA.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let mut f = line.split('\t');
        match section {
            "[countries]" => {
                if let (Some(code), Some(name)) = (f.next(), f.next()) {
                    p.countries.insert(code, name);
                }
            }
            "[regions]" => {
                if let (Some((country, code)), Some(name)) = (f.next().and_then(|k| k.split_once('.')), f.next()) {
                    p.regions.insert((country, code), name);
                }
            }
            _ => {
                let (Some(lat), Some(lon), Some(name), Some(country)) = (
                    f.next().and_then(|v| v.parse::<f32>().ok()),
                    f.next().and_then(|v| v.parse::<f32>().ok()),
                    f.next(),
                    f.next(),
                ) else {
                    continue;
                };
                let cell = (lat.floor() as i16, lon.floor() as i16);
                p.grid.entry(cell).or_default().push(p.cities.len() as u32);
                p.cities.push(City { lat, lon, name, country, region: f.next().unwrap_or("") });
            }
        }
    }
    p
});

/// A named place: city, region (state, province; may be empty) and country.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub city: &'static str,
    pub region: &'static str,
    pub country: &'static str,
}

fn km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let (dp, dl) = (p2 - p1, (lon2 - lon1).to_radians());
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    6371.0 * 2.0 * a.sqrt().asin()
}

/// The nearest listed city to a position, if one is within reach.
pub fn nearest(lat: f64, lon: f64) -> Option<Place> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let p = &*PLACES;
    let (cy, cx) = (lat.floor() as i16, lon.floor() as i16);
    let mut best: Option<(f64, &City)> = None;
    for dy in -1..=1 {
        for dx in -1..=1 {
            // Cells wrap around at the date line.
            let x = (i32::from(cx) + dx + 180).rem_euclid(360) - 180;
            let Some(cell) = p.grid.get(&(cy + dy, x as i16)) else { continue };
            for &i in cell {
                let c = &p.cities[i as usize];
                let d = km(lat, lon, f64::from(c.lat), f64::from(c.lon));
                if best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, c));
                }
            }
        }
    }
    let (d, c) = best?;
    (d <= MAX_KM).then(|| Place {
        city: c.name,
        region: p.regions.get(&(c.country, c.region)).copied().unwrap_or(""),
        country: p.countries.get(c.country).copied().unwrap_or(c.country),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_get_their_city_region_and_country() {
        let munich = nearest(48.1372, 11.5756).unwrap();
        assert_eq!((munich.city, munich.region, munich.country), ("Munich", "Bavaria", "Germany"));
        let lisbon = nearest(38.7223, -9.1393).unwrap();
        assert_eq!((lisbon.city, lisbon.country), ("Lisbon", "Portugal"));
        let sydney = nearest(-33.8688, 151.2093).unwrap();
        assert_eq!((sydney.city, sydney.country), ("Sydney", "Australia"));
        // Close to the date line.
        assert_eq!(nearest(-16.43, 179.40).map(|p| p.country), Some("Fiji"));
    }

    #[test]
    fn districts_carry_the_name_of_their_city() {
        for (sight, lat, lon, city) in [
            ("Eiffel Tower", 48.8584, 2.2945, "Paris"),
            ("Sacré-Cœur", 48.8867, 2.3431, "Paris"),
            ("Old Port", 43.2951, 5.3740, "Marseille"),
            ("Big Ben", 51.5007, -0.1246, "London"),
            ("Wembley Stadium", 51.5560, -0.2796, "London"),
            ("Times Square", 40.7580, -73.9855, "New York City"),
            ("Hagia Sophia", 41.0086, 28.9802, "Istanbul"),
            ("Grand Palace", 13.7500, 100.4913, "Bangkok"),
            ("Shibuya Crossing", 35.6595, 139.7005, "Tokyo"),
            // Neighbours that are places of their own.
            ("St Mark's Square", 45.4341, 12.3388, "Venice"),
            ("Palace of Versailles", 48.8049, 2.1204, "Versailles"),
            ("Windsor Castle", 51.4839, -0.6044, "Windsor"),
        ] {
            assert_eq!(nearest(lat, lon).unwrap().city, city, "{sight}");
        }
        let numbered = |c: &&City| c.country == "FR" && c.name.ends_with(|c: char| c.is_ascii_digit());
        assert_eq!(PLACES.cities.iter().find(numbered).map(|c| c.name), None);
    }

    #[test]
    fn the_open_sea_and_nonsense_have_no_place() {
        assert_eq!(nearest(0.0, -30.0), None, "mid-Atlantic");
        assert_eq!(nearest(91.0, 0.0), None);
        assert_eq!(nearest(f64::NAN, 0.0), None);
    }
}
