"""Readiness waits that keep working when file descriptors exceed FD_SETSIZE."""

import selectors


def readable(sources, timeout):
    """Return the sources that can be read, like ``select.select(sources, [], [], timeout)[0]``.

    ``select.select`` raises ``ValueError`` for descriptors at or above 1024, which a
    long-running host reaches after many connections. ``poll`` has no such limit.
    """
    with selectors.PollSelector() as selector:
        for source in sources:
            selector.register(source, selectors.EVENT_READ)
        return [key.fileobj for key, _ in selector.select(timeout)]
