#!/usr/bin/env python3
"""Scripted offline harness for the website's desktop demo recording.

Plays one stage of a canned run: edits files in the workspace, prints Claude
stream-json events with usage, and writes the handoff. Makes no network
requests and uses no credentials. desktop/demo/record.mjs runs it through the
router; see desktop/demo/README.md.
"""

import argparse
import json
import re
import sys
import time
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("--role", required=True)
parser.add_argument("--model", required=True)
parser.add_argument("--prompt-file", required=True)
parser.add_argument("--handoff-file", required=True)
parser.add_argument("--seconds", type=float, default=4)
args = parser.parse_args()

prompt = Path(args.prompt_file).read_text()
run_id = re.search(r"runs/([^/]+)/", args.prompt_file)
state = Path(".model-router/demo-harness") / (run_id.group(1) if run_id else "run")
state.mkdir(parents=True, exist_ok=True)
counter = state / f"{args.role}.count"
attempt = int(counter.read_text()) + 1 if counter.exists() else 1
counter.write_text(str(attempt))


def edit(path, old, new):
    file = Path(path)
    text = file.read_text()
    assert old in text, f"{path}: expected text is missing"
    file.write_text(text.replace(old, new, 1))


def write(path, text):
    Path(path).parent.mkdir(parents=True, exist_ok=True)
    Path(path).write_text(text)


RETRY_AFTER_1 = '''
def retry_delay(response, attempt):
    """Seconds to wait before retrying a failed delivery."""
    header = response.headers.get("Retry-After")
    if header and header.isdigit():
        return int(header)
    return min(BASE_DELAY * 2 ** attempt, MAX_BACKOFF)
'''

RETRY_AFTER_2 = '''
def retry_delay(response, attempt, now=None):
    """Seconds to wait before retrying a failed delivery.

    Honours Retry-After in both forms (delta-seconds and HTTP-date), capped
    at MAX_RETRY_AFTER so one endpoint can't park a delivery for hours.
    """
    header = response.headers.get("Retry-After", "").strip()
    if header.isdigit():
        return min(int(header), MAX_RETRY_AFTER)
    if header:
        try:
            when = parsedate_to_datetime(header)
        except (TypeError, ValueError):
            when = None
        if when is not None:
            now = now or datetime.now(timezone.utc)
            return max(0, min((when - now).total_seconds(), MAX_RETRY_AFTER))
    return min(BASE_DELAY * 2 ** attempt, MAX_BACKOFF)
'''

TEST_1 = """

def test_retry_after_seconds_wins_over_backoff():
    response = FakeResponse(503, {"Retry-After": "120"})
    assert retry_delay(response, attempt=1) == 120
"""

TEST_2 = """

def test_retry_after_is_capped_at_ten_minutes():
    response = FakeResponse(429, {"Retry-After": "86400"})
    assert retry_delay(response, attempt=1) == 600


def test_retry_after_http_date():
    now = datetime(2026, 12, 4, 21, 0, 0, tzinfo=timezone.utc)
    response = FakeResponse(503, {"Retry-After": "Fri, 04 Dec 2026 21:02:00 GMT"})
    assert retry_delay(response, attempt=1, now=now) == 120
"""


def webhook_stage():
    """Webhook retries ignore Retry-After: a review sends one repair back."""
    tests = [
        {
            "command": "pytest tests/test_webhooks.py",
            "status": "passed",
            "required": True,
        }
    ]
    if args.role == "research":
        return (
            [
                ("Read", "payments/webhooks.py"),
                ("Bash", "rg -n 'Retry-After|retry_delay' payments tests"),
                ("Read", "tests/test_webhooks.py"),
            ],
            (
                "Retry-After is parsed in `deliver()` and then dropped: `retry_delay()` only "
                "looks at the attempt number, so every retry uses exponential backoff."
            ),
            {
                "summary": "deliver() reads Retry-After but retry_delay() never sees it; "
                "every retry falls back to exponential backoff (2s doubling, capped at 15 min).",
                "verdict": "complete",
                "findings": [
                    {
                        "severity": "advisory",
                        "description": "Providers send Retry-After as seconds or as an HTTP-date; both need handling.",
                    }
                ],
                "decisions": [
                    "Change retry_delay() to take the response; keep backoff as the fallback."
                ],
                "files_changed": [],
                "tests": [],
                "next_steps": [
                    "Pass the response into retry_delay()",
                    "Cap the wait",
                    "Test both header forms",
                ],
                "unresolved": [],
            },
        )
    if args.role == "implementation" and attempt == 1:
        edit(
            "payments/webhooks.py",
            '\ndef retry_delay(attempt):\n    """Seconds to wait before retrying a failed delivery."""\n    return min(BASE_DELAY * 2 ** attempt, MAX_BACKOFF)\n',
            RETRY_AFTER_1,
        )
        edit(
            "payments/webhooks.py",
            "retry_delay(attempt)",
            "retry_delay(response, attempt)",
        )
        edit(
            "payments/webhooks.py",
            '        retry_after = response.headers.get("Retry-After")\n',
            "",
        )
        edit(
            "tests/test_webhooks.py",
            "retry_delay(1) == 4",
            "retry_delay(FakeResponse(503), 1) == 4",
        )
        edit(
            "tests/test_webhooks.py",
            "retry_delay(2) == 8",
            "retry_delay(FakeResponse(503), 2) == 8",
        )
        edit(
            "tests/test_webhooks.py",
            "retry_delay(20) == 900",
            "retry_delay(FakeResponse(503), 20) == 900",
        )
        Path("tests/test_webhooks.py").write_text(
            Path("tests/test_webhooks.py").read_text() + TEST_1
        )
        return (
            [
                ("Edit", "payments/webhooks.py"),
                ("Edit", "tests/test_webhooks.py"),
                ("Bash", "pytest tests/test_webhooks.py -q"),
            ],
            "retry_delay() now takes the response and uses Retry-After seconds when present. 4 passed.",
            {
                "summary": "retry_delay() honours a numeric Retry-After header and falls back to backoff.",
                "verdict": "complete",
                "findings": [],
                "decisions": [
                    "Kept the backoff path unchanged for responses without the header."
                ],
                "files_changed": ["payments/webhooks.py", "tests/test_webhooks.py"],
                "tests": tests,
                "unresolved": [],
            },
        )
    if args.role == "implementation":
        edit("payments/webhooks.py", RETRY_AFTER_1, RETRY_AFTER_2)
        edit(
            "payments/webhooks.py",
            "MAX_BACKOFF = 900\n",
            "MAX_BACKOFF = 900\nMAX_RETRY_AFTER = 600  # 10 minutes\n",
        )
        edit(
            "payments/webhooks.py",
            "import random\n",
            "import random\nfrom datetime import datetime, timezone\nfrom email.utils import parsedate_to_datetime\n",
        )
        Path("tests/test_webhooks.py").write_text(
            Path("tests/test_webhooks.py").read_text() + TEST_2
        )
        edit(
            "tests/test_webhooks.py",
            "from payments.webhooks",
            "from datetime import datetime, timezone\n\nfrom payments.webhooks",
        )
        return (
            [
                ("Read", "review findings"),
                ("Edit", "payments/webhooks.py"),
                ("Edit", "tests/test_webhooks.py"),
                ("Bash", "pytest tests/test_webhooks.py -q"),
            ],
            "Added the 10-minute cap and HTTP-date parsing, with a test for each. 6 passed.",
            {
                "summary": "Retry-After is honoured in both forms and capped at 10 minutes (MAX_RETRY_AFTER = 600).",
                "verdict": "complete",
                "findings": [],
                "decisions": [
                    "A past or unparseable HTTP-date falls back to 0 or backoff instead of raising.",
                    "The cap applies only to Retry-After; backoff keeps its 15-minute ceiling.",
                ],
                "files_changed": ["payments/webhooks.py", "tests/test_webhooks.py"],
                "tests": tests,
                "unresolved": [],
            },
        )
    if args.role == "review" and attempt == 1:
        return (
            [("Bash", "git diff -- payments tests"), ("Read", "payments/webhooks.py")],
            "Two problems: the header is uncapped, and HTTP-date values are ignored.",
            {
                "summary": "Needs changes: Retry-After is uncapped, and the HTTP-date form is ignored.",
                "verdict": "needs_changes",
                "findings": [
                    {
                        "severity": "blocking",
                        "description": "No cap: `Retry-After: 86400` parks a delivery for a day. The task asks for 10 minutes.",
                    },
                    {
                        "severity": "blocking",
                        "description": "`Retry-After: Fri, 04 Dec 2026 21:02:00 GMT` falls through to backoff. RFC 9110 allows HTTP-dates.",
                    },
                ],
                "decisions": [],
                "files_changed": [],
                "tests": tests,
                "unresolved": [],
            },
        )
    if args.role == "review":
        return (
            [("Bash", "git diff -- payments tests"), ("Bash", "pytest -q")],
            "Both findings are fixed and covered by tests.",
            {
                "summary": "Pass: the cap and HTTP-date handling are in, each with a test. Full suite green.",
                "verdict": "pass",
                "findings": [
                    {
                        "severity": "advisory",
                        "description": "Consider logging when the cap truncates a provider's Retry-After.",
                    }
                ],
                "decisions": [],
                "files_changed": [],
                "tests": [
                    {"command": "pytest -q", "status": "passed", "required": True}
                ],
                "unresolved": [],
            },
        )
    return (
        [("Read", "prior handoffs"), ("Bash", "git diff --stat")],
        "Brief written.",
        {
            "summary": "Webhook retries now honour Retry-After (seconds or HTTP-date), capped at 10 minutes. "
            "Review asked for the cap and HTTP-date support; one repair pass added both. 2 files, 3 tests.",
            "verdict": "complete",
            "findings": [],
            "decisions": ["Backoff is unchanged for responses without Retry-After."],
            "files_changed": ["payments/webhooks.py", "tests/test_webhooks.py"],
            "tests": [{"command": "pytest -q", "status": "passed", "required": True}],
            "next_steps": ["Ship to a new branch for review."],
            "unresolved": [],
        },
    )


def refunds_stage():
    """Idempotency keys for refunds: passes review first time."""
    if args.role == "implementation":
        edit(
            "payments/refunds.py", "def create_refund(charge_id, amount):\n", IDEMPOTENT
        )
        write("tests/test_refunds.py", REFUND_TEST)
        return (
            [
                ("Read", "payments/refunds.py"),
                ("Edit", "payments/refunds.py"),
                ("Edit", "tests/test_refunds.py"),
                ("Bash", "pytest tests/test_refunds.py -q"),
            ],
            "POST /refunds accepts an Idempotency-Key and replays the first response. 2 passed.",
            {
                "summary": "create_refund() stores the first response per Idempotency-Key for 24 h and replays it.",
                "verdict": "complete",
                "findings": [],
                "decisions": [
                    "Keys are scoped to the merchant so two merchants can reuse a key."
                ],
                "files_changed": ["payments/refunds.py", "tests/test_refunds.py"],
                "tests": [
                    {
                        "command": "pytest tests/test_refunds.py",
                        "status": "passed",
                        "required": True,
                    }
                ],
                "unresolved": [],
            },
        )
    return (
        [("Bash", "git diff"), ("Bash", "pytest -q")],
        "Looks right.",
        {
            "summary": "Pass: a retried refund with the same key returns the stored response and creates no second refund.",
            "verdict": "pass",
            "findings": [],
            "decisions": [],
            "files_changed": [],
            "tests": [{"command": "pytest -q", "status": "passed", "required": True}],
            "unresolved": [],
        },
    )


IDEMPOTENT = """def create_refund(charge_id, amount, idempotency_key=None, merchant_id=None):
    if idempotency_key:
        stored = IDEMPOTENCY.get((merchant_id, idempotency_key))
        if stored is not None:
            return stored
    refund = _create_refund(charge_id, amount)
    if idempotency_key:
        IDEMPOTENCY.set((merchant_id, idempotency_key), refund, ttl=86400)
    return refund


def _create_refund(charge_id, amount):
"""

REFUND_TEST = """from payments.refunds import create_refund


def test_same_key_returns_the_first_refund():
    first = create_refund("ch_1", 500, idempotency_key="k1", merchant_id="m1")
    again = create_refund("ch_1", 500, idempotency_key="k1", merchant_id="m1")
    assert again == first
"""

scenario = webhook_stage if "Retry-After" in prompt else refunds_stage
if "Stripe SDK" in prompt and args.role == "implementation":
    time.sleep(args.seconds)
    print(
        "API Error: 529 Overloaded. The model is temporarily overloaded; try again later.",
        file=sys.stderr,
    )
    sys.exit(1)

tools, text, handoff = scenario()
session = f"demo-{args.role}-{attempt}"
print(
    json.dumps(
        {
            "type": "system",
            "subtype": "init",
            "session_id": session,
            "model": args.model,
            "tools": ["Bash", "Read", "Edit"],
        }
    ),
    flush=True,
)
step = args.seconds / (len(tools) + 1)
for i, (tool, target) in enumerate(tools):
    time.sleep(step)
    key = "command" if tool == "Bash" else "file_path"
    content = [
        {"type": "tool_use", "id": f"tool_{i}", "name": tool, "input": {key: target}}
    ]
    print(
        json.dumps(
            {
                "type": "assistant",
                "message": {
                    "role": "assistant",
                    "model": args.model,
                    "content": content,
                },
            }
        ),
        flush=True,
    )
time.sleep(step)
Path(args.handoff_file).write_text(json.dumps(handoff, indent=2))
body = f"{text}\n\n<router-handoff>\n{json.dumps(handoff)}\n</router-handoff>"
print(
    json.dumps(
        {
            "type": "assistant",
            "message": {
                "role": "assistant",
                "model": args.model,
                "content": [{"type": "text", "text": body}],
            },
        }
    ),
    flush=True,
)
tokens = {
    "research": (18200, 1400),
    "implementation": (41800, 5200),
    "review": (23600, 1900),
    "summary": (9800, 900),
}[args.role]
usage = {
    "input_tokens": tokens[0] + 1300 * attempt,
    "output_tokens": tokens[1],
    "cache_read_input_tokens": tokens[0] // 2,
}
print(
    json.dumps(
        {
            "type": "result",
            "subtype": "success",
            "is_error": False,
            "result": body,
            "session_id": session,
            "usage": usage,
            "total_cost_usd": round(tokens[0] * 3e-6 + tokens[1] * 15e-6, 4),
        }
    ),
    flush=True,
)
