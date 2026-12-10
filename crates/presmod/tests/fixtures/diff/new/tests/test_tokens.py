"""Demonstrations for `tokenize` with a limit.

```python
tokenize("a b", limit=1)
```
"""

from demo.tokens import tokenize

ONE = 1.0
TWO = 2
THREE = 3
FOUR = 4
FIVE = 5
SIX = 6
SEVEN = 7
EIGHT = 8
NINE = 9
TEN = 10


def test_last():
    assert tokenize(" ") == ["", ""]


def test_words():
    """Words become tokens.

    Each word is one token.
    """
    assert tokenize("a b") == ["a", "b"]


def test_new_name():
    """Spaces split.

    More text.
    """
    assert tokenize("a  b") == ["a", "b"]


def test_added():
    """Added."""
    assert tokenize("c") == ["c"]


def test_only_docstring():
    """Only a docstring."""


def test_renamed():
    assert tokenize("x") == ["x"]


class TestEdges:
    """Edge cases of `tokenize`.

    Some edges.
    """

    CASE = ""

    def test_empty(self):
        """Empty text."""
        assert tokenize("") == [""]


class TestAdded:
    def test_any(self):
        assert True
