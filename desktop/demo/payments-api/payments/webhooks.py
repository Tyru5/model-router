"""Outbound webhook delivery with retries."""

import random
import time

import requests

BASE_DELAY = 2
MAX_BACKOFF = 900
MAX_ATTEMPTS = 8


def retry_delay(attempt):
    """Seconds to wait before retrying a failed delivery."""
    return min(BASE_DELAY * 2**attempt, MAX_BACKOFF)


def deliver(endpoint, payload, sleep=time.sleep):
    for attempt in range(MAX_ATTEMPTS):
        response = requests.post(endpoint.url, json=payload, timeout=10)
        if response.status_code < 400:
            return response
        if response.status_code not in (429, 500, 502, 503, 504):
            response.raise_for_status()
        retry_after = response.headers.get("Retry-After")
        sleep(retry_delay(attempt) + random.random())
    raise RuntimeError(f"{endpoint.url}: gave up after {MAX_ATTEMPTS} attempts")
