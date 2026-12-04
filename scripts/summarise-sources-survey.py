#!/usr/bin/env python3
"""Turn the raw survey of yt-dlp sources (tests/sources.rs) into a summary.

    python3 scripts/summarise-sources-survey.py <survey.jsonl> <sources.json> <out.json>

<sources.json> is the list made by scripts/list-ytdlp-sources.py. The summary is printed;
<out.json> gets one short record per source, grouped the same way.

Every result describes ONE public reference link per source (the one yt-dlp's own tests
use), read from ONE network on ONE day. A failure says that link could not be read here;
it does not prove the site is unsupported. A success is real: XDM read it.
"""
import collections
import json
import re
import sys

survey_path, sources_path, out_path = sys.argv[1:4]
sources = json.load(open(sources_path))
rows = {}
for line in open(survey_path):
    r = json.loads(line)
    rows[r["key"]] = r

# Ordered: the first rule that matches names the reason.
REASONS = [
    ("not_a_web_address", r"invalid url"),
    ("drm", r"\bdrm\b|copy protection"),
    ("live_only", r"live stream|is live|not currently live|live event|will begin|premieres|upcoming|offline|not live"),
    ("empty_list", r"list is empty|no videos xdm can read"),
    ("site_unreachable", r"resolve|nodename|name or service|certificate|ssl:|getaddrinfo"),
    ("needs_sign_in", r"sign[- ]?in|log[- ]?in|logged|account|authenticat|credential|subscrib|subscription|premium|purchase|\bpaid\b|members?[- ]only|cookies|registered|password|private|netrc|rental|not authorized|unauthorized|http error 401"),
    ("region_blocked", r"geo|your country|your location|your region|in your area|not available in|not available from|only available in|outside|territor"),
    ("site_blocks_tools", r"http error 403|forbidden|cloudflare|captcha|not a bot|http error 429|too many requests|limiting requests|impersonat|access denied|http error 418|blocked|http error 412"),
    ("link_gone", r"http error 404|not found|removed|no longer|deleted|does not exist|doesn't exist|unavailable|not available|expired|http error 410|has ended|no video|taken down|invalid id|not exist"),
    ("site_unreachable", r"timed out|timeout|took too long|connection|http error 50\d|bad gateway|stopped responding|unreachable|refused|reset by peer|eof occurred"),
    ("extractor_out_of_date", r"unable to extract|report this issue|nonetype|keyerror|index out of range|failed to parse|unsupported url|no suitable|extractor error|not subscriptable|has no attribute|expected string|unable to download|failed to execute|couldn't read|json|must be|indices"),
]


def reason_for(message):
    low = (message or "").lower()
    for name, pattern in REASONS:
        if re.search(pattern, low):
            return name
    return "other"


def classify(src, r):
    if r is None:
        return "no_reference_link", None
    kind, adapter = r.get("kind"), r.get("adapter")
    if kind == "media" and adapter == "ytdlp":
        if r.get("fetched"):
            return "downloaded", None
        return "options_listed_sample_failed", reason_for(r.get("fetch_error"))
    if kind == "playlist":
        return "list_read", None
    if kind == "media":
        return "read_by_xdm_itself", None
    if kind == "file":
        return "plain_file", None
    if kind == "torrent":
        return "read_by_xdm_itself", None
    return "not_read", reason_for(r.get("message"))


groups = collections.OrderedDict()
out = []
for src in sorted(sources, key=lambda s: s["key"].lower()):
    r = rows.get(src["key"])
    outcome, reason = classify(src, r)
    rec = {"source": src["key"], "name": src.get("name") or src["key"], "outcome": outcome}
    if reason:
        rec["reason"] = reason
    if not src.get("working", True):
        rec["marked_broken_by_ytdlp"] = True
    if src.get("netrc"):
        rec["account_site"] = True
    if r:
        rec["link"] = r["url"]
        if r.get("top"):
            rec["best_option"] = r["top"]
        if r.get("variants"):
            rec["options"] = r["variants"]
        if r.get("entries"):
            rec["items"] = r["entries"]
        if r.get("fetched"):
            rec["sample_bytes"] = r["fetched"]
        note = r.get("message") or r.get("fetch_error")
        if note:
            rec["said"] = note[:240]
    out.append(rec)
    groups.setdefault(outcome, []).append(rec)

total = len(out)
tested = total - len(groups.get("no_reference_link", []))
print(f"{total} sources in yt-dlp; {tested} have a public reference link and were read through XDM\n")
order = ["downloaded", "list_read", "options_listed_sample_failed", "read_by_xdm_itself", "plain_file", "not_read", "no_reference_link"]
for name in order:
    g = groups.get(name, [])
    broken = sum(1 for x in g if x.get("marked_broken_by_ytdlp"))
    print(f"{len(g):5d}  {name}" + (f"   ({broken} of them marked broken by yt-dlp itself)" if broken else ""))
    reasons = collections.Counter(x.get("reason") for x in g if x.get("reason"))
    for k, v in reasons.most_common():
        print(f"         {v:4d}  {k}")
worked = sum(len(groups.get(k, [])) for k in ("downloaded", "list_read", "options_listed_sample_failed"))
print(f"\nread successfully by the yt-dlp engine through XDM: {worked} of {tested} ({100 * worked / tested:.0f}%)")

json.dump({"sources": total, "tested": tested, "counts": {k: len(v) for k, v in groups.items()}, "results": out}, open(out_path, "w"), ensure_ascii=False, indent=1)
