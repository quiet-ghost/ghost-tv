"""The provider mode's one saved choice: whether the watch page uses the theater layout.

One bit in its own folder, apart from the demo's profile and any account data. Every failure is
silent and leaves the choice to the running player.
"""

import contextlib
import os
import stat
from pathlib import Path

FOLDER = "ghost-tv-blood-viewer"
NAME = "theater"


@contextlib.contextmanager
def _open_folder(path: Path, create: bool):
    """A descriptor for `path`, reached without following any link."""
    if not path.is_absolute() or ".." in path.parts:
        raise OSError("unsafe preference folder")
    flags = os.O_PATH | os.O_DIRECTORY | os.O_NOFOLLOW
    current = os.open(path.anchor, flags)
    try:
        for part in path.parts[1:]:
            if create:
                with contextlib.suppress(FileExistsError):
                    os.mkdir(part, 0o700, dir_fd=current)
            following = os.open(part, flags, dir_fd=current)
            os.close(current)
            current = following
            info = os.fstat(current)
            # A shared parent such as /tmp is safe only while others cannot rename our entries.
            shared = info.st_mode & stat.S_IWOTH and not info.st_mode & stat.S_ISVTX
            if info.st_uid not in (0, os.getuid()) or shared:
                raise OSError("unsafe preference folder")
        info = os.fstat(current)
        if info.st_uid != os.getuid() or info.st_mode & 0o022:
            raise OSError("unsafe preference folder")
        yield current
    finally:
        os.close(current)


class TheaterPreference:
    def __init__(self, folder: Path):
        self.folder = folder

    @classmethod
    def from_environment(cls) -> "TheaterPreference":
        """Call it with the owner's environment, before a private one replaces it."""
        state = os.environ.get("XDG_STATE_HOME", "")
        # The XDG base directory rules ignore relative values.
        if not os.path.isabs(state):
            state = os.path.join(os.path.expanduser("~"), ".local", "state")
        return cls(Path(state) / FOLDER)

    def load(self) -> bool:
        try:
            with _open_folder(self.folder, create=False) as folder:
                # Non-blocking, so that a pipe left under this name cannot stall the launch.
                flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
                with open(os.open(NAME, flags, dir_fd=folder), "rb") as file:
                    info = os.fstat(file.fileno())
                    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid():
                        return False
                    return file.read(3) == b"1\n"
        except OSError:
            return False

    def save(self, enabled: bool) -> bool:
        part = f".{NAME}.{os.urandom(8).hex()}"
        try:
            with _open_folder(self.folder, create=True) as folder:
                flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
                descriptor = os.open(part, flags, 0o600, dir_fd=folder)
                try:
                    with open(descriptor, "wb") as file:
                        file.write(b"1\n" if enabled else b"0\n")
                    os.replace(part, NAME, src_dir_fd=folder, dst_dir_fd=folder)
                finally:
                    with contextlib.suppress(FileNotFoundError):
                        os.unlink(part, dir_fd=folder)
        except OSError:
            return False
        return True
