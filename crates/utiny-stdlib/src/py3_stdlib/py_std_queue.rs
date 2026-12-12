// Deterministic virtual `py3/0.1` standard library source for the `queue` module (FIX-10, SPEC-PY-001 AC-PY-08).
pub(super) const PY_STD_QUEUE: &str = r##"class Empty(Exception):
    pass

class Full(Exception):
    pass

class Queue:
    def __init__(self, maxsize=0):
        self.maxsize = maxsize
        self._items = []

    def put(self, item, block=True, timeout=None):
        self._items.append(item)
        return None

    def get(self, block=True, timeout=None):
        if len(self._items) == 0:
            raise Empty()
        item = self._items[0]
        self._items = self._items[1:]
        return item

    def empty(self):
        return len(self._items) == 0

    def qsize(self):
        return len(self._items)

    def task_done(self):
        return None

    def join(self):
        return None

class LifoQueue(Queue):
    pass

class PriorityQueue(Queue):
    pass
"##;
