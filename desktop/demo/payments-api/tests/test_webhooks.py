from payments.webhooks import retry_delay


class FakeResponse:
    def __init__(self, status_code, headers=None):
        self.status_code = status_code
        self.headers = headers or {}


def test_backoff_doubles():
    assert retry_delay(1) == 4
    assert retry_delay(2) == 8


def test_backoff_is_capped():
    assert retry_delay(20) == 900
