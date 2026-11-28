import sys

from comic_worker.protocol import configure_logging, run_loop


def main() -> int:
    configure_logging()
    return run_loop()


if __name__ == "__main__":
    raise SystemExit(main())
