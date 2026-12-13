"""Print the GZ31 report index in section code order."""

import re
from pathlib import Path

for path in sorted(Path(__file__).with_name("gz31-report").glob("*.md")):
    text = path.read_text(encoding="utf-8")
    heading = text.splitlines()[0].lstrip("# ")
    # The baseline names its card in the opening paragraph. Later headings
    # can cite several earlier cards before naming their own at the end.
    cards = re.findall(r"#\d+", heading) or re.findall(r"card #\d+", text)
    card = cards[-1].split()[-1] if cards else "unknown"
    title = re.sub(r"\s*\((?:card )?#\d+\)$", "", heading)
    title = re.sub(r", (?:card )?#\d+\)$", ")", title)
    print(path.stem, title.removeprefix(path.stem).strip(": "), card, sep="\t")
