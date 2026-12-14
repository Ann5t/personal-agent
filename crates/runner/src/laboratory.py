# Bootstrapped by the interpreter inside the disposable sandbox. Output is
# opaque until the host validates the envelope and the names independently.
import base64
import json
import os
import sys


def emit(name, contents):
    if not isinstance(name, str) or not isinstance(contents, (str, bytes, bytearray)):
        raise TypeError("emit(filename, bytes or text)")
    data = contents.encode("utf-8") if isinstance(contents, str) else contents
    print("\n!pa.output:" + json.dumps([name, base64.b64encode(data).decode("ascii")]), flush=True)


def install_wheel(*filenames):
    """Expose a verified, pure Python wheel to this process only.

    This runs inside the outer OS sandbox. Do not extract files, run installers,
    evaluate .pth hooks, resolve transitive dependencies or contact a registry.
    """
    import csv
    import hashlib
    import io
    import zipfile
    from email.parser import BytesParser

    paths = []
    for filename in filenames:
        path = os.path.abspath(os.fspath(filename))
        if not path.endswith(".whl") or os.path.commonpath((os.getcwd(), path)) != os.getcwd():
            raise ValueError("choose an input .whl inside the disposable copy")
        with zipfile.ZipFile(path) as package:
            files = {item.filename: item for item in package.filelist if not item.is_dir()}
            if (len(files) != len([f for f in package.filelist if not f.is_dir()])
                    or len(files) > 12000 or sum(f.file_size for f in files.values()) > 128 << 20):
                raise ValueError("duplicate entries or wheel exceeds this run's unpacking budget")
            manifest, = (name for name in files if name.endswith(".dist-info/WHEEL") and name.count("/") == 1)
            root = manifest.rsplit("/", 1)[0]
            record = root + "/RECORD"
            info = BytesParser().parsebytes(package.read(manifest), headersonly=True)
            if (info.get("Wheel-Version", "").split(".")[0] != "1"
                    or info.get("Root-Is-Purelib", "").lower() != "true"
                    or not any(x in ("py3-none-any", "py3%d-none-any" % sys.version_info.minor)
                               for x in info.get_all("Tag", []))):
                raise ValueError("only portable Python 3 wheels are supported in this sandbox")
            rows = csv.reader(io.TextIOWrapper(package.open(record), encoding="utf8", newline=""))
            seen = set()
            for name, code, size in rows:
                if name not in files or name in seen:
                    raise ValueError("invalid wheel record")
                seen.add(name)
                if name == record:
                    continue
                algo, expected = code.split("=", 1)
                if algo not in ("sha256", "sha384", "sha512") or files[name].file_size != int(size):
                    raise ValueError("wheel size or digest type not supported")
                h = hashlib.new(algo)
                with package.open(name) as source:
                    while chunk := source.read(65536):
                        h.update(chunk)
                if base64.urlsafe_b64encode(h.digest()).decode().rstrip("=") != expected:
                    raise ValueError("wheel digest mismatch")
            if record not in seen or files.keys() - seen - {record+".jws", record+".p7s"}:
                raise ValueError("incomplete wheel record")
            prefix = root[:-len(".dist-info")] + ".data/purelib/"
            if any(x.startswith(prefix) for x in seen):
                paths.append(os.path.join(path, *prefix.rstrip("/").split("/")))
            paths.append(path)
    sys.path.extend(path for path in paths if path not in sys.path)


def prepare_wheels(*filenames):
    # MXC restricts Windows GUI libraries including some loaded by _ctypes.
    # SymPy needs only native long width here. Keep the restriction, original
    # wheel, ctypes and other imports intact. Only the pinned runtime copy of
    # this module is compiled using the equivalent standard struct operation.
    install_wheel(*filenames)
    if sys.platform != 'win32':
        return
    import zipimport

    class PureMath(zipimport.zipimporter):
        def get_code(self, fullname):
            if fullname != 'sympy.external.gmpy':
                return super().get_code(fullname)
            source = self.get_source(fullname)
            source = source.replace('from ctypes import c_long, sizeof', 'import struct')
            source = source.replace('sizeof(c_long)', 'struct.calcsize("l")')
            return compile(source, self.get_filename(fullname), 'exec', dont_inherit=True)

    for name in filenames:
        if os.path.basename(name) == 'sympy-1.14.0-py3-none-any.whl':
            folder = os.path.join(os.path.abspath(name), 'sympy', 'external')
            sys.path_importer_cache[folder] = PureMath(folder)


# Use normal project-first import order after isolating and loading the bridge.
# Some distributions include a stdlib package named test.
sys.path.insert(0, os.getcwd())
