"""Verify the 303 historical listings and 360 independent native sale units."""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1] / "crates" / "bando-data-access" / "resources"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def product_index(data, count, label):
    products = data["products"]
    require(len(products) == count, f"{label}: expected {count} products")
    require(len({p["id"] for p in products}) == count, f"{label}: duplicate product IDs")
    pairs = [(v["id"], (p, v)) for p in products for v in p["variants"]]
    require(len(pairs) == 360 and len(dict(pairs)) == 360,
            f"{label}: expected 360 unique price record IDs")
    return dict(pairs)


def validate(seed, legacy, catalog):
    current = product_index(seed, 360, "native seed")
    historical = product_index(legacy, 303, "legacy seed")
    website = product_index(catalog, 303, "website catalog")
    require(set(current) == set(historical) == set(website), "price record IDs differ")
    require({p["id"] for p in legacy["products"]} == {p["id"] for p in catalog["products"]},
            "legacy site listing IDs differ from website catalog")
    for data, label in ((seed, "native seed"), (legacy, "legacy seed")):
        require(all(data[k] == [] for k in ("orders", "clients", "aliases")),
                f"{label}: operational records must be absent")
        require(len(data["categories"]) == len(catalog["categories"]) + 2,
                f"{label}: category count differs")
    require(all(p.get("saleUnit") is True and len(p["variants"]) == 1
                for p in seed["products"]), "native products must be one independent sale unit")
    expected = {}
    for record_id, (old_product, old_variant) in historical.items():
        new_product, new_variant = current[record_id]
        require(all(old_product.get(k) == new_product.get(k) for k in ("siteId", "siteCode")),
                f"site identity changed for {record_id}")
        require(all(old_variant.get(k) == new_variant.get(k) for k in
                    ("wholesale", "semi", "retail", "officialRetail", "url", "officialOptionId")),
                f"historical price/source changed for {record_id}")
        if len(old_product["variants"]) > 1:
            expected[f'{old_product["id"]}|{record_id}'] = new_product["id"]
        else:
            require(old_product["id"] == new_product["id"],
                    f"singleton product ID changed for {record_id}")
    require(len(expected) == 90 and seed["productMappings"] == expected,
            "split-product mapping is missing, extra or incorrect")
    return len(seed["products"]), len(current), len(seed["categories"])


def load_inputs():
    return tuple(json.loads((ROOT / name).read_text(encoding="utf-8")) for name in
                 ("state-seed.json", "legacy-state-seed-303.json", "catalog.json"))


if __name__ == "__main__":
    products, prices, categories = validate(*load_inputs())
    print(f"PASS: 303 historical listings, {products} independent products, "
          f"{prices} unique prices, {categories} categories, 90 exact mappings, empty orders/clients/aliases")
