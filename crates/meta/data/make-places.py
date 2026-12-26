#!/usr/bin/env python3
"""Writes places.tsv from the GeoNames dumps.

    base=https://download.geonames.org/export/dump
    curl -O $base/cities15000.zip -O $base/admin1CodesASCII.txt -O $base/countryInfo.txt
    unzip cities15000.zip
    python3 make-places.py FOLDER > places.tsv

FOLDER holds the three text files.

GeoNames lists parts of a city as sections (left out) or as places of their
own. The latter keep their position but get the city's name, so that all of
Paris is "Paris". A place is part of a city when it lies within 30 km of it and

- both have the same municipality code, in the countries where the codes go
  down to the municipality, and the city has more than 200,000 people; or
- it lies in one of the areas of CITY_AREAS.

Of the places in a municipality, the city is the one with the highest seat of
government, and among equals the one with the most people.
"""

import math
import sys
from pathlib import Path

NAME, LAT, LON, FEATURE, COUNTRY, ADMIN1, ADMIN4, PEOPLE = 1, 4, 5, 7, 8, 10, 13, 14

# How many of a place's four codes it takes to tell the municipality.
MUNICIPALITY = {
    "AT": 3, "BE": 4, "BR": 2, "CA": 3, "CH": 3, "DE": 4, "DK": 2, "ES": 3, "FI": 3,
    "FR": 4, "IT": 3, "NL": 2, "NO": 2, "PL": 3, "PT": 2, "SE": 2,
}

# Towns of their own that GeoNames lists under the code of the city next to them.
SEPARATE = {"San Vicent del Raspeig", "Tassin-la-Demi-Lune"}

# Cities made of several municipalities, boroughs or districts: the city's
# name, and the codes its area begins with.
CITY_AREAS = {
    "BE": [("Brussels", ["BRU"])],
    "CH": [("Winterthur", ["ZH", "110", "230"])],
    "CN": [("Beijing", ["22"]), ("Shanghai", ["23"])],
    "CZ": [("Prague", ["52"])],
    "GB": [("London", ["ENG", "GLA"])],
    "HK": [("Hong Kong", [])],
    "IE": [("Dublin", ["L", "33"])],
    "JP": [
        ("Tokyo", ["40", ward])
        for ward in (
            "1851510 1852083 1852140 1853655 1855502 1855848 1857091 1858665 1859308 1859779 1861322 1864487 "
            "1865187 1865750"
        ).split()
    ]
    + [("Kyoto", ["22", "1857906", "26102"])],
    "MO": [("Macau", [])],
    "MX": [("Mexico City", ["09"])],
    "MY": [("Kuala Lumpur", ["14"])],
    "NZ": [("Auckland", ["E7", "076"])],
    "RU": [("Moscow", ["48"])],
    "SG": [("Singapore", [])],
    "TH": [("Bangkok", ["40"])],
    "TR": [("Istanbul", ["34"])],
    "UA": [("Kyiv", ["12"])],
    "US": [("New York City", ["NY", county]) for county in ("005", "047", "061", "081", "085")],
    "VN": [("Ho Chi Minh City", ["79"])],
}

FARTHEST_KM = 30
CITY_PEOPLE = 200_000
# Seats of government: country, region, district and so on.
SEATS = ["PPLC", "PPLA", "PPLA2", "PPLA3", "PPLA4", "PPLA5"]


def rows(path):
    with open(path, encoding="utf-8") as f:
        return [line.rstrip("\n").split("\t") for line in f if not line.startswith("#")]


def km(a, b):
    lat1, lon1, lat2, lon2 = (math.radians(float(p[i])) for p in (a, b) for i in (LAT, LON))
    h = math.sin((lat2 - lat1) / 2) ** 2 + math.cos(lat1) * math.cos(lat2) * math.sin((lon2 - lon1) / 2) ** 2
    return 2 * 6371 * math.asin(math.sqrt(h))


def codes(place):
    return place[ADMIN1 : ADMIN4 + 1]


def people(place):
    return int(place[PEOPLE])


def rank(place):
    seat = SEATS.index(place[FEATURE]) if place[FEATURE] in SEATS else len(SEATS)
    return (-seat, people(place))


def foremost(places):
    """The place with the highest rank for each key."""
    out = {}
    for key, place in places:
        if key not in out or rank(place) > rank(out[key]):
            out[key] = place
    return out


def municipality(place):
    depth = MUNICIPALITY.get(place[COUNTRY], 0)
    code = codes(place)[:depth]
    return (place[COUNTRY], *code) if code and all(code) else None


def main(folder):
    places = [p for p in rows(folder / "cities15000.txt") if p[FEATURE] != "PPLX"]
    by_name = foremost(((p[COUNTRY], p[NAME]), p) for p in places)
    by_municipality = foremost((municipality(p), p) for p in places)

    def city_of(place):
        """The city `place` is part of, or `place` itself."""
        for name, area in CITY_AREAS.get(place[COUNTRY], []):
            if codes(place)[: len(area)] == area:
                city = by_name[place[COUNTRY], name]
                return city if km(city, place) <= FARTHEST_KM else place
        key = municipality(place)
        if key is None or place[NAME] in SEPARATE:
            return place
        city = by_municipality[key]
        return city if people(city) > CITY_PEOPLE and km(city, place) <= FARTHEST_KM else place

    cities = [(p, city_of(p)) for p in places]
    countries = {c[COUNTRY] for _, c in cities}
    regions = {f"{c[COUNTRY]}.{c[ADMIN1]}" for _, c in cities}

    print("# Cities with more than 15,000 people, from GeoNames (https://www.geonames.org), CC BY 4.0.")
    print("# Written by make-places.py, which gives city districts the name of their city.")
    print("# Sections: countries (code, name), regions (country.code, name), cities (lat, lon, name, country, region code).")
    print("[countries]")
    for c in sorted(rows(folder / "countryInfo.txt")):
        if c[0] in countries:
            print(c[0], c[4], sep="\t")
    print("[regions]")
    for r in sorted(rows(folder / "admin1CodesASCII.txt")):
        if r[0] in regions:
            print(r[0], r[1], sep="\t")
    print("[cities]")
    for p, city in cities:
        region = city[ADMIN1] if city[ADMIN1] != "00" else ""
        print(f"{float(p[LAT]):.3f}", f"{float(p[LON]):.3f}", city[NAME], city[COUNTRY], region, sep="\t")


main(Path(sys.argv[1]))
