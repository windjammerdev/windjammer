# Python twin of agent_loop.wj: the same records, the same validation order, the same output.
import re

def category_of(text):
    if text == "hw":
        return ("ok", "hardware")
    if text == "sw":
        return ("ok", "software")
    if text == "svc":
        return ("ok", "service")
    return ("err", f"unknown category {text}")

def parse_int10(s):
    return int(s) if re.fullmatch(r"[+-]?[0-9]+", s) else None

def parse_item(line):
    fields = [f.strip() for f in line.split(",")]
    if len(fields) != 5:
        return {"err": f"expected 5 fields in '{line}', found {len(fields)}"}
    price = parse_int10(fields[3])
    if price is None:
        return {"err": f"bad price '{fields[3]}'"}
    quantity = parse_int10(fields[4])
    if quantity is None:
        return {"err": f"bad quantity '{fields[4]}'"}
    cat = category_of(fields[2])
    if cat[0] == "err":
        return {"err": cat[1]}
    return {"ok": {"sku": fields[0], "name": fields[1], "category": cat[1], "price_cents": price, "quantity": quantity}}

def parse_order(id, line):
    parts = [p.strip() for p in line.split(":")]
    if len(parts) != 2:
        return {"err": f"order {id}: expected 'customer: sku*n, ...'"}
    lines = []
    for entry in parts[1].split(","):
        e = entry.strip()
        if e == "":
            continue
        pieces = [p.strip() for p in e.split("*")]
        count = (parse_int10(pieces[1]) or 0) if len(pieces) == 2 else 1
        if count <= 0:
            return {"err": f"order {id}: bad count in '{e}'"}
        lines.append((pieces[0], count))
    return {"ok": {"id": id, "customer": parts[0], "lines": lines}}

def load_catalog(text):
    catalog = {}
    errors = []
    for line in text.split("\n"):
        if line.strip() == "" or line.startswith("#"):
            continue
        r = parse_item(line)
        if "ok" in r:
            catalog[r["ok"]["sku"]] = r["ok"]
        else:
            errors.append(r["err"])
    return catalog, errors

def fill(catalog, order, summary):
    total = 0
    for sku, count in order["lines"]:
        item = catalog.get(sku)
        if item is None:
            return {"err": f"order {order['id']}: unknown sku {sku}"}
        if item["quantity"] < count:
            return {"err": f"order {order['id']}: only {item['quantity']} of {sku} left, {count} wanted"}
        total += item["price_cents"] * count
    for sku, count in order["lines"]:
        item = catalog.get(sku)
        if item is not None:
            item["quantity"] -= count
        summary["units"] += count
    summary["orders"] += 1
    summary["revenue_cents"] += total
    return {"ok": total}

def money(cents):
    sign = "-" if cents < 0 else ""
    c = -cents if cents < 0 else cents
    rest = c % 100
    pad = "0" if rest < 10 else ""
    return f"{sign}${c // 100}.{pad}{rest}"

def by_category(catalog):
    stock = {}
    for item in catalog.values():
        stock[item["category"]] = stock.get(item["category"], 0) + item["quantity"]
    return sorted(stock.items(), key=lambda kv: kv[0])

catalog_text = """# sku, name, category, price in cents, quantity
k100, keyboard, hw, 4999, 12
m200, mouse, hw, 1999, 30
e300, editor license, sw, 12900, 100
s400, support hour, svc, 9000, 40
x500, broken line, hw
c600, cable, hw, 499, 200
d700, debugger license, sw, 25000, 5
q800, query tool, sw, abc, 3"""
orders_text = """ann: k100*2, m200*2, c600*5
bob: e300, s400*3
cy: d700*6
dee: z999
eve: m200*10, c600*20, s400
fay: k100, k100, e300*2"""
catalog, errors = load_catalog(catalog_text)
summary = {"orders": 0, "revenue_cents": 0, "units": 0, "rejected": errors}
id = 1
out = []
for line in orders_text.split("\n"):
    o = parse_order(id, line)
    if "ok" in o:
        who = o["ok"]["customer"]
        f = fill(catalog, o["ok"], summary)
        if "ok" in f:
            out.append(f"order {id} {who}: {money(f['ok'])}")
        else:
            summary["rejected"].append(f["err"])
    else:
        summary["rejected"].append(o["err"])
    id += 1
out.append(f"orders filled: {summary['orders']}, units: {summary['units']}, revenue: {money(summary['revenue_cents'])}")
for category, units in by_category(catalog):
    out.append(f"  {category}: {units} in stock")
expensive = sorted(i["name"] for i in catalog.values() if i["price_cents"] > 10000)
out.append(f"over $100: {', '.join(expensive)}")
out.append(f"rejected ({len(summary['rejected'])}):")
for r in summary["rejected"]:
    out.append(f"  {r}")
print("\n".join(out))
