#!/usr/bin/env python3
"""List every site extractor in a yt-dlp source checkout with its public reference link.

    git clone --depth 1 --branch <version> https://github.com/yt-dlp/yt-dlp
    python3 scripts/list-ytdlp-sources.py yt-dlp sources.json

The output feeds `tests/sources.rs` (XDM_SOURCES_JSON). Nothing is downloaded here.
"""
import json
import sys


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    sys.path.insert(0, sys.argv[1])
    from yt_dlp.extractor import gen_extractor_classes

    def weight(t):
        # Prefer a link yt-dlp's own tests don't skip, and a single video over a list.
        return (10 if t.get('skip') else 0) + (1 if any(k in t for k in ('playlist', 'playlist_mincount', 'playlist_count')) else 0)

    out = []
    for ie in gen_extractor_classes():
        try:
            tests = sorted(ie.get_testcases(include_onlymatching=False), key=weight)
        except Exception:
            tests = []
        test = {'url': tests[0]['url'], 'skip': tests[0].get('skip')} if tests else None
        out.append({'key': ie.ie_key(), 'name': ie.IE_NAME, 'working': bool(getattr(ie, '_WORKING', True)),
                    'netrc': getattr(ie, '_NETRC_MACHINE', None), 'test': test})
    with open(sys.argv[2], 'w') as f:
        json.dump(out, f)
    print(f"{len(out)} extractors, {sum(1 for o in out if o['test'])} with a reference link, "
          f"{sum(1 for o in out if not o['working'])} marked broken by yt-dlp")


if __name__ == '__main__':
    main()
