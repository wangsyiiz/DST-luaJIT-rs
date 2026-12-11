#!/usr/bin/env python3
"""Generate artifacts/items_catalog.json from DST inventory image atlases.

Primary source: data/databundles/images.zip
  images/inventoryimages.xml + inventoryimages{1,2,3,4}.xml
Each <Element name="xxx.tex" u1 u2 v1 v2/> becomes one item (deduped).

Names:
  prefab --UPPER--> STRINGS.NAMES from scripts.zip!scripts/strings.lua
         --English name--> chinese_s.po msgstr
Missing mappings fall back to the prefab name.
"""

import argparse
import json
import os
import re
import sys
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_SERVER = "/home/jerry/source/dst-server"
DEFAULT_OUT = os.path.join(ROOT, "artifacts", "items_catalog.json")
ATLASES = [
    "inventoryimages",
    "inventoryimages1",
    "inventoryimages2",
    "inventoryimages3",
    "inventoryimages4",
]


def unquote(text):
    text = text.strip()
    if len(text) >= 2 and text[0] == '"' and text[-1] == '"':
        text = text[1:-1]
    return re.sub(
        r"\\(.)",
        lambda m: {"n": "\n", "t": "\t", '"': '"', "\\": "\\", "r": "\r"}.get(
            m.group(1), m.group(1)
        ),
        text,
    )


def table_block(text, key):
    match = re.search(rf"(?m)^[ \t]*{re.escape(key)}[ \t]*=", text)
    if match is None:
        return ""
    start = text.find("{", match.end())
    if start < 0:
        return ""
    depth = 0
    quote = None
    escape = False
    for pos in range(start, len(text)):
        ch = text[pos]
        if quote:
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == quote:
                quote = None
            continue
        if ch in "\"'":
            quote = ch
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return text[start + 1 : pos]
    return ""


def parse_names(strings_lua):
    block = table_block(strings_lua, "NAMES")
    names = {}
    pattern = re.compile(
        r'^\s*([A-Za-z0-9_]+)\s*=\s*"((?:[^"\\]|\\.)*)"\s*,?\s*$', re.M
    )
    for match in pattern.finditer(block):
        names.setdefault(match.group(1).upper(), unquote('"' + match.group(2) + '"'))
    return names


def parse_po(text):
    entries = {}
    msgid = None
    msgstr = None
    field = None

    def flush():
        nonlocal msgid, msgstr, field
        if msgid and msgstr:
            entries.setdefault(msgid, msgstr)
        msgid = None
        msgstr = None
        field = None

    for raw in text.splitlines():
        line = raw.rstrip("\r")
        if line.startswith("msgid "):
            if msgid is not None and msgstr is not None:
                flush()
            msgid = unquote(line[6:])
            msgstr = None
            field = "msgid"
        elif line.startswith("msgstr "):
            msgstr = unquote(line[7:])
            field = "msgstr"
        elif line.startswith('"') and field is not None:
            value = unquote(line)
            if field == "msgid":
                msgid = (msgid or "") + value
            else:
                msgstr = (msgstr or "") + value
        elif not line.strip():
            if msgid is not None and msgstr is not None:
                flush()
    if msgid is not None and msgstr is not None:
        flush()
    return entries


def zip_member(zf, name):
    try:
        return zf.read(name)
    except KeyError:
        raise SystemExit(f"missing zip member: {name}")


def parse_atlas(xml, atlas):
    data = []
    for tag in re.findall(r"<Element\b[^>]*/>", xml):
        attrs = dict(re.findall(r'(\w+)="([^"]*)"', tag))
        name = attrs.get("name", "")
        if not name.endswith(".tex"):
            continue
        prefab = name[: -len(".tex")]
        try:
            uv = [float(attrs[key]) for key in ("u1", "u2", "v1", "v2")]
        except (KeyError, ValueError):
            continue
        data.append(
            {
                "prefab": prefab,
                "icon": prefab,
                "atlas": atlas,
                "uv": uv,
            }
        )
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--server-dir",
        default=os.environ.get("DSTJIT_DST_SERVER", DEFAULT_SERVER),
        help=f"DST dedicated server root (default: {DEFAULT_SERVER})",
    )
    parser.add_argument(
        "--out",
        default=DEFAULT_OUT,
        help=f"output JSON (default: {DEFAULT_OUT})",
    )
    args = parser.parse_args()

    server = os.path.abspath(args.server_dir)
    bundles = os.path.join(server, "data", "databundles")
    images_zip = os.path.join(bundles, "images.zip")
    scripts_zip = os.path.join(bundles, "scripts.zip")
    if not os.path.isfile(images_zip):
        raise SystemExit(f"missing {images_zip}")
    if not os.path.isfile(scripts_zip):
        raise SystemExit(f"missing {scripts_zip}")

    items = {}
    with zipfile.ZipFile(images_zip) as zf:
        for atlas in ATLASES:
            member = f"images/{atlas}.xml"
            xml = zip_member(zf, member).decode("utf-8", "replace")
            for item in parse_atlas(xml, atlas):
                items.setdefault(item["prefab"], item)

    with zipfile.ZipFile(scripts_zip) as zf:
        strings_lua = zip_member(zf, "scripts/strings.lua").decode("utf-8", "replace")
        chinese_po = zip_member(zf, "scripts/languages/chinese_s.po").decode(
            "utf-8", "replace"
        )
    names = parse_names(strings_lua)
    chinese = parse_po(chinese_po)

    result = []
    for prefab in sorted(items):
        item = items[prefab]
        key = prefab.upper()
        if key in names:
            name_en = names[key]
            name_zh = chinese.get(name_en) or name_en
        else:
            name_en = prefab
            name_zh = prefab
        result.append(
            {
                "prefab": prefab,
                "name_en": name_en,
                "name_zh": name_zh,
                "icon": item["icon"],
                "atlas": item["atlas"],
                "uv": item["uv"],
            }
        )

    if len(result) < 1000:
        raise SystemExit(f"catalog too small: {len(result)} items")

    payload = {"generated_from": server, "items": result}
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(payload, handle, ensure_ascii=False, indent=2)
        handle.write("\n")
    print(f"items_catalog: {len(result)} items -> {args.out}")


if __name__ == "__main__":
    try:
        main()
    except BrokenPipeError:
        sys.exit(1)
