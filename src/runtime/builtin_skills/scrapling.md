# scrapling

## Purpose
Scrapling 라이브러리가 설치되어 있으면 바로 사용하고, 없으면 설치 후 사용한다.

## Usage
1. Python 실행 가능 여부를 확인한다.
2. 다음 명령으로 Scrapling 설치 여부를 확인한다.
   - `python -c "import importlib.util; print(importlib.util.find_spec('scrapling') is not None)"`
3. 결과가 `False`면 설치한다.
   - 최소: `pip install scrapling`
   - Fetcher/CLI까지 사용: `pip install "scrapling[shell]"` 후 `scrapling install`
4. 결과가 `True`면 바로 사용한다.
   - Python 코드: `from scrapling.fetchers import Fetcher`
   - CLI: `scrapling shell` 또는 `scrapling extract get "https://example.com" out.md`

## Rules
- 가상환경(venv/conda)이 활성화된 상태에서 설치/실행한다.
- 설치 실패 시 Python 버전(3.10+)과 pip 경로를 먼저 점검한다.
- 동적 사이트 기능 사용 시 브라우저 의존성 설치(`scrapling install`)를 누락하지 않는다.
