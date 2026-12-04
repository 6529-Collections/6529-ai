# The models page's data

6529.io/ai/models lists every model in the interim registry, with what
it is, its license, its files, the memory each needs, whether the app
runs it today, and the scores its publisher reports. The page reads two
files, `models.json` and `sections.json`, which `build_models_page.py`
makes from this repository's registry and `curated.json`.

`curated.json` is the hand-written part: each model's name, section,
description, parameters, context length, benchmark scores with the URL
of the model card they come from, and the speeds 6529 AI measured.
Every score is a number printed in the cited card at the registry's
pinned revision; the build checks that it appears there.

```bash
python3 -I deploy/ai-page/build_models_page.py fetch --repo . --cache CACHE
python3 -I deploy/ai-page/build_models_page.py build --repo . --cache CACHE --curated deploy/ai-page/curated.json --out OUT
```

`fetch` saves the model cards and config files the registry names, and
nothing else. `build` writes `models.json`, `sections.json` and a
README with the counts and every score's source into OUT, and prints a
line starting `PROBLEM` for each registry folder `curated.json` doesn't
describe yet. Copy the two JSON files into the frontend's content for
the page.

"Runs in the app today" follows the app's own rule in
`crates/ai-models/src/registry.rs`: the entry's engine is llama.cpp,
whisper.cpp or stable-diffusion.cpp, and one of the app's routes serves
what it makes. The memory a variant needs is its size divided by 0.85,
the fit rule of the page's first run (`crates/ai-web/static/first-run.js`).
