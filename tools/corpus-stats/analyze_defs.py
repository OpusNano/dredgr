#!/usr/bin/env python3
"""Corpus statistics over Cardigann YAML definitions. Usage: analyze_defs.py <defs_dir> [<defs_dir>...]"""
import sys, re, glob, os, collections, json
import yaml

C = collections.Counter
stats = collections.defaultdict(C)
examples = collections.defaultdict(dict)
sizes = []


def note(bucket, key, name):
    stats[bucket][key] += 1
    examples[bucket].setdefault(key, name)


def walk(node, path, fn):
    fn(node, path)
    if isinstance(node, dict):
        for k, v in node.items():
            walk(v, path + (str(k),), fn)
    elif isinstance(node, list):
        for v in node:
            walk(v, path + ("[]",), fn)


TEMPLATE = re.compile(r"\{\{(.*?)\}\}", re.S)
FUNC = re.compile(r"^\s*(-?\s*)?(if|else if|else|end|range|join|re_replace|and|or|eq|ne|not|with|len|index|print|printf|lt|gt|le|ge)\b")
VAR = re.compile(r"\.(Config|Query|Result|Categories|Keywords|DownloadUri|Today|True|False)(\.[A-Za-z_0-9$-]+)*")
PSEUDO = re.compile(r":{1,2}([a-zA-Z-]+)(\()?")

RX_FEATURES = {
    "lookahead": re.compile(r"\(\?[=!]"),
    "lookbehind": re.compile(r"\(\?<[=!]"),
    "named_group": re.compile(r"\(\?(<[A-Za-z_]|P<|')"),
    "backref": re.compile(r"\\[1-9]|\\k<"),
    "inline_flags": re.compile(r"\(\?[imsxn-]+[:)]"),
    "atomic": re.compile(r"\(\?>"),
    "possessive": re.compile(r"[+*?}]\+"),
    "lazy": re.compile(r"[+*?}]\?"),
    "unicode_class": re.compile(r"\\[pP]\{"),
    "conditional": re.compile(r"\(\?\("),
    "balancing": re.compile(r"\(\?<[A-Za-z_]*-"),
    "repl_named": re.compile(r"\$\{"),
}


def main(dirs):
    files = []
    for d in dirs:
        files += sorted(glob.glob(os.path.join(d, "*.yml")))
    n = 0
    for f in files:
        name = os.path.basename(f)
        raw = open(f, encoding="utf-8", errors="replace").read()
        sizes.append(len(raw))
        try:
            d = yaml.safe_load(raw)
        except Exception as e:
            note("yaml_errors", type(e).__name__, name)
            continue
        n += 1
        for k in d.keys():
            note("top_keys", k, name)
        note("type", d.get("type"), name)
        note("encoding", str(d.get("encoding")).upper(), name)
        note("language", d.get("language"), name)
        note("n_links", len(d.get("links") or []), name)
        if "requestDelay" in d:
            note("requestDelay", d["requestDelay"], name)
        for k in ("followredirect", "testlinktorrent", "certificates", "legacylinks", "replaces", "allowdownloadredirect"):
            if k in d:
                note("header_flags", f"{k}={d[k] if not isinstance(d[k], list) else 'list'}", name)
        caps = d.get("caps") or {}
        for k in caps:
            note("caps_keys", k, name)
        for m, ps in (caps.get("modes") or {}).items():
            note("modes", m, name)
            for p in ps or []:
                note("mode_params", f"{m}:{p}", name)
        note("n_catmappings", min(len(caps.get("categorymappings") or []), 200) // 25 * 25, name)
        for cm in caps.get("categorymappings") or []:
            for k in cm:
                note("catmapping_keys", k, name)
        for s in d.get("settings") or []:
            note("settings_type", s.get("type"), name)
            note("settings_name", s.get("name"), name)
            for k in s:
                note("settings_keys", k, name)
        if "settings" not in d:
            note("settings_type", "<absent: default user/pass>", name)
        login = d.get("login")
        if login:
            note("login_method", login.get("method", "<none>"), name)
            for k in login:
                note("login_keys", k, name)
            if "captcha" in login:
                note("captcha_type", (login["captcha"] or {}).get("type"), name)
            for k in (login.get("test") or {}):
                note("login_test_keys", k, name)
        else:
            note("login_method", "<no login block>", name)
        search = d.get("search") or {}
        for k in search:
            note("search_keys", k, name)
        paths = search.get("paths") or ([{"path": search.get("path")}] if "path" in search else [])
        note("n_paths", len(paths), name)
        rtypes = set()
        for p in paths:
            for k in p:
                note("path_keys", k, name)
            r = (p.get("response") or {})
            rtypes.add(r.get("type", "html"))
            for k in r:
                note("response_keys", k, name)
            if "method" in p:
                note("path_method", str(p["method"])[:40], name)
        for rt in rtypes:
            note("response_type", rt, name)
        note("response_type_combo", "+".join(sorted(rtypes)), name)
        rows = search.get("rows") or {}
        for k in rows:
            note("rows_keys", k, name)
        for flt in rows.get("filters") or []:
            note("row_filters", flt.get("name"), name)
        for fname, fdef in (search.get("fields") or {}).items():
            base = fname.split("|")[0]
            if "|" in fname:
                for mod in fname.split("|")[1:]:
                    note("field_modifiers", mod, name)
            if not (base.startswith("_") or "_" in base):
                note("field_names", base, name)
            if isinstance(fdef, dict):
                for k in fdef:
                    note("field_keys", k, name)
        dl = d.get("download")
        if dl:
            note("download_block", "present", name)
            for k in dl:
                note("download_keys", k, name)
            for k in (dl.get("before") or {}):
                note("download_before_keys", k, name)
            for s in dl.get("selectors") or []:
                for k in s:
                    note("download_selector_keys", k, name)

        def visit(node, path):
            if isinstance(node, dict):
                if "name" in node and ("args" in node or len(node) == 1) and path and path[-1] == "[]" and len(path) >= 2 and path[-2] in ("filters", "keywordsfilters", "preprocessingfilters"):
                    fname = node["name"]
                    note("filters", fname, name)
                    note("filters_by_site", f"{path[-2]}:{fname}", name)
                    args = node.get("args")
                    if fname in ("regexp", "re_replace"):
                        pat = args[0] if isinstance(args, list) else args
                        pat = str(pat)
                        for feat, rx in RX_FEATURES.items():
                            if rx.search(pat):
                                note("regex_features", feat, name)
                        if isinstance(args, list) and len(args) > 1 and RX_FEATURES["repl_named"].search(str(args[1])):
                            note("regex_features", "replacement_${}", name)
                        note("regex_total", "patterns", name)
                    if fname in ("dateparse", "timeparse"):
                        note("date_formats", str(args), name)
                        for tok in re.findall(r"y+|M+|d+|H+|h+|m+|s+|f+|F+|t+|z+|K|'[^']*'|\\.", str(args)):
                            note("date_tokens", tok if not tok.startswith("'") else "'literal'", name)
                    if fname in ("fuzzytime", "timeago", "reltime", "diacritics", "split", "trim", "validate") and args is not None:
                        note("filter_args_shape", f"{fname}:{type(args).__name__}", name)
                if "selector" in node and isinstance(node["selector"], str):
                    sel = node["selector"]
                    kind = "sel"
                    for m in PSEUDO.finditer(re.sub(r'"[^"]*"|\'[^\']*\'', '""', sel)):
                        note("selector_pseudo", m.group(1) + ("()" if m.group(2) else ""), name)
                    if "{{" in sel:
                        note("selector_templated", "yes", name)
            if isinstance(node, str) and "{{" in node:
                for m in TEMPLATE.finditer(node):
                    body = m.group(1).strip()
                    note("template_total", "actions", name)
                    for fn in re.findall(r"\b(if|else|end|range|join|re_replace|and|or|eq|ne|not|with|len|index|printf|print|lt|gt|le|ge|slice|urlquery|html|js)\b", re.sub(r'"(\\.|[^"\\])*"', '""', body)):
                        note("template_funcs", fn, name)
                    if ":=" in body:
                        note("template_funcs", ":= (var decl)", name)
                    if "|" in re.sub(r'"(\\.|[^"\\])*"', '""', body):
                        note("template_funcs", "| (pipeline)", name)
                    if body.startswith("-") or body.endswith("-"):
                        note("template_funcs", "{{- trim -}}", name)
                    for v in VAR.finditer(body):
                        full = v.group(0)
                        top = full.split(".")[1]
                        if top in ("Query", "Today", "DownloadUri"):
                            key = ".".join(full.split(".")[:3]) if top != "DownloadUri" else ".".join(full.split(".")[:3])
                            note("template_vars", key, name)
                        else:
                            note("template_vars", "." + top, name)

        walk(d, (), visit)

    print(f"files={len(files)} parsed={n} bytes: total={sum(sizes)} median={sorted(sizes)[len(sizes)//2]} max={max(sizes)}")
    order = ["yaml_errors", "top_keys", "type", "encoding", "n_links", "requestDelay", "header_flags", "caps_keys", "modes", "mode_params",
             "n_catmappings", "catmapping_keys", "settings_type", "settings_keys", "login_method", "login_keys", "captcha_type", "login_test_keys",
             "search_keys", "n_paths", "path_keys", "path_method", "response_type", "response_type_combo", "response_keys", "rows_keys", "row_filters",
             "field_names", "field_keys", "field_modifiers", "download_block", "download_keys", "download_before_keys", "download_selector_keys",
             "filters", "filters_by_site", "filter_args_shape", "regex_total", "regex_features", "date_tokens", "selector_pseudo", "selector_templated",
             "template_total", "template_funcs", "template_vars"]
    for b in order:
        if b not in stats:
            continue
        items = stats[b].most_common()
        print(f"\n## {b} ({len(items)} distinct)")
        lim = 60
        print("  " + "; ".join(f"{k}={v}" + (f" (e.g. {examples[b][k]})" if v <= 3 else "") for k, v in items[:lim]))
        if len(items) > lim:
            print(f"  ... +{len(items)-lim} more")
    print(f"\n## date_formats distinct={len(stats['date_formats'])}; top 25:")
    print("  " + "; ".join(f"{k!r}={v}" for k, v in stats["date_formats"].most_common(25)))
    print(f"\n## settings_name top 40 of {len(stats['settings_name'])}:")
    print("  " + "; ".join(f"{k}={v}" for k, v in stats["settings_name"].most_common(40)))
    print(f"\n## language distinct={len(stats['language'])} top: " + "; ".join(f"{k}={v}" for k, v in stats["language"].most_common(12)))


if __name__ == "__main__":
    main(sys.argv[1:])
