# Scrapling

Use this skill to run Scrapling workflows safely: if Scrapling is installed, use it immediately; if not, install it first, then continue.

## When to Use This Skill

Use this skill when the task involves:

- Scrapling-based web scraping
- Scrapling CLI commands (`scrapling shell`, `scrapling extract ...`)
- Scrapling Python APIs (`scrapling.fetchers`, sessions, spiders)
- Environment setup for Scrapling before running scraping tasks

## Install-or-Use Flow

### Step 1: Check Python availability

```bash
python --version
```

If Python is unavailable, stop and ask for a Python-enabled environment.

### Step 2: Check whether Scrapling is installed

```bash
python -c "import importlib.util; print(importlib.util.find_spec('scrapling') is not None)"
```

- If output is `True`, use Scrapling directly.
- If output is `False`, install Scrapling.

### Step 3: Install Scrapling when missing

Minimal package:

```bash
pip install scrapling
```

Fetcher/CLI-ready setup:

```bash
pip install "scrapling[shell]"
scrapling install
```

### Step 4: Use Scrapling

Python usage:

```python
from scrapling.fetchers import Fetcher
```

CLI usage:

```bash
scrapling shell
scrapling extract get "https://example.com" out.md
```

## Rules

- Prefer an active virtual environment (venv/conda) before installation.
- On install failures, verify Python version (3.10+) and pip path/interpreter alignment.
- For dynamic website features, do not skip browser dependency setup (`scrapling install`).
