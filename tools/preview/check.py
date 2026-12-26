"""Check the actual Slint binary and paired service with no normal account or profile."""
from __future__ import annotations

import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import tomllib
from urllib.request import urlopen
from xml.etree import ElementTree

from dependencies import ROOT, CLIENT, FONT_HASH, VERSION

FONT = "https://raw.githubusercontent.com/google/fonts/a85815a42757630ce188fdad368c2dfc444d4773/ofl/notosanssc/NotoSansSC%5Bwght%5D.ttf"
PACKAGE = "io.github.ann5t.personalagent.preview"
NS = "{http://schemas.android.com/apk/res/android}"
SERVICE = ["-p", "agent-chat-service", "--bin", "agent-chat-service"]
SLINT = ["--manifest-path", str(CLIENT / "Cargo.toml"), "--bin", "personal-agent-slint"]


def check_extension(raw, version):
    info = json.loads(raw)
    if (info["version"] != version.replace("-preview.", ".")
            or info["manifest_version"] != 3
            or sorted(info["permissions"]) != ["activeTab", "scripting"]
            or info["incognito"] != "not_allowed"
            or info["action"]["default_popup"] != "review.html"
            or {"background", "host_permissions", "content_scripts", "externally_connectable",
                "optional_permissions", "optional_host_permissions", "web_accessible_resources"} & info.keys()
            or "connect-src 'none'" not in info["content_security_policy"]["extension_pages"].split("; ")):
        raise ValueError("Check browser excerpt permissions, permissions policy and preview version")


def check_versions():
    def read(path):
        return tomllib.loads(path.read_text("utf8"))

    check_extension((ROOT / "apps/browser-clip/manifest.json").read_bytes(), VERSION)
    manifest = ElementTree.parse(CLIENT / "android/AndroidManifest.xml").getroot()
    code = int(manifest.get(NS + "versionCode"))
    if (not re.fullmatch(r"\d+\.\d+\.\d+-preview\.\d+", VERSION)
            or (ROOT / "tools/preview-version").read_text("ascii").strip() != VERSION
            or read(ROOT / "apps/chat-service/Cargo.toml")["package"]["version"] != VERSION
            or manifest.get(NS + "versionName") != VERSION or manifest.get("package") != PACKAGE
            or code <= int((ROOT / "apps/android/version-code").read_text().strip())
            or manifest.find("application").get(NS + "debuggable", "false") != "false"):
        raise ValueError("Inconsistent preview versions, package name or debug flag")
    permissions = {item.get(NS + "name") for item in manifest.findall("uses-permission")}
    if not {"android.permission.CAMERA", "android.permission.POST_NOTIFICATIONS"} <= permissions:
        raise ValueError("Camera or notification permission missing")
    cameras = {item.get(NS + "name"): item.get(NS + "required", "true")
               for item in manifest.findall("uses-feature") if item.get(NS + "name", "").startswith("android.hardware.camera")}
    if not {"android.hardware.camera", "android.hardware.camera.autofocus"} <= cameras.keys() or set(cameras.values()) != {"false"}:
        raise ValueError("Pairing without a camera must remain available")
    for name, lock in (("personal-agent-slint", CLIENT / "Cargo.lock"), ("agent-chat-service", ROOT / "Cargo.lock")):
        if [x["version"] for x in read(lock)["package"] if x["name"] == name] != [VERSION]:
            raise ValueError("Stale Cargo.lock for " + name)
    print("Personal Agent", VERSION, PACKAGE, code, flush=True)


def font(path):
    if not path.exists():
        with urlopen(FONT, timeout=60) as response:
            data = response.read(20 * 1024 * 1024)
        if hashlib.sha256(data).hexdigest() != FONT_HASH:
            raise ValueError("Unverified font download")
        with path.open("xb") as out:
            out.write(data)
    if hashlib.sha256(path.read_bytes()).hexdigest() != FONT_HASH:
        raise ValueError("Unexpected font file")
    return path.resolve()


def terminal_samples(binary, data, address, folder, env):
    """Run the real terminal command without writing an invitation to CI output."""
    import pty
    import termios

    def screen(*args, rows=42, cols=92, success=True):
        master, slave = pty.openpty()
        try:
            termios.tcsetwinsize(slave, (rows, cols))
            result = subprocess.run([binary, "--pair", data, *args], cwd=folder, env=env, timeout=10,
                                    stdout=slave, stderr=subprocess.PIPE)
            if success != (result.returncode == 0):
                raise RuntimeError("Unexpected terminal pairing result")
            if not success:
                return ""
            os.set_blocking(master, False)
            chunks = []
            while True:
                try:
                    chunk = os.read(master, 8192)
                    if not chunk:
                        break
                    chunks.append(chunk)
                except BlockingIOError:
                    break
            return b"".join(chunks).decode("utf8").replace("\r", "")
        finally:
            os.close(slave)
            os.close(master)

    # There is deliberately no real remote host. The test client maps the advertised
    # test address back to the disposable loopback listener after decoding the QR.
    host = address.replace("127.0.0.1:", "phone.invalid:")
    screen(success=False)
    screen("0.0.0.0:9", success=False)
    captured = subprocess.run([binary, "--pair", data, host], env=env, timeout=10, capture_output=True)
    if captured.returncode == 0 or captured.stdout:
        raise RuntimeError("Invitation must not be redirected into a log")
    raw = screen(host)
    lines = re.findall(r"^\x1b\[30;107m([ ▄▀█]+)\x1b\[0m$", raw, flags=re.MULTILINE)
    if not lines or host not in raw or "pa1 " in raw or "连接码" in raw:
        raise RuntimeError("Expected only the terminal QR code")
    width = len(lines[0])
    if len(lines) != (width + 1) // 2 or any(len(row) != width for row in lines):
        raise RuntimeError("Truncated or wrapped QR")
    pixels = bytes(0 if ch in ink else 255 for row in lines for ink in ("▀█", "▄█") for ch in row)
    (folder / "terminal.gray").write_bytes(pixels[:width * width])
    for result in (screen(host, cols=28), screen(host, rows=16), screen("--code", host)):
        code = re.search(r"连接码  (\d{11})\n", result)
        if not code or host not in result or "pa1 " in result or "\x1b[" in result:
            raise RuntimeError("Expected only manual pairing")
    (folder / "terminal.code").write_text(code[1], encoding="ascii")


def check_release_boundary(address, data, invitation=None):
    """An unversioned or foreign client must close before enrolment."""
    cert = (data / "server.der").read_bytes()
    host, port = address.rsplit(":", 1)
    for version in (("other-preview", None, VERSION) if invitation else ("other-preview", None)):
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        tls.load_verify_locations(cadata=cert)
        if version:
            tls.set_alpn_protocols(["personal-agent/" + version])
        # OpenSSL 3.0 can report "unknown error" for this alert. Observe the
        # peer's TLS alert in the test client, without relying on error text.
        alerts = []

        def record_alert(_socket, direction, _tls_version, content, message, _data):
            if direction == "read" and content == 21:  # TLS Alert
                alerts.append(message)

        if version == "other-preview":
            tls._msg_callback = record_alert
        with socket.create_connection((host, int(port)), timeout=5) as raw:
            with raw.makefile("rb") as greeting:
                if int.from_bytes(greeting.read(4), "big") != len(cert) or greeting.read(len(cert)) != cert:
                    raise ValueError("Unexpected server identity")
            try:
                with tls.wrap_socket(raw, server_hostname="personal-agent.local") as channel:
                    if version == VERSION:
                        login = json.dumps({"invite": invitation.split()[-1], "token": os.urandom(32).hex()}).encode()
                        channel.sendall(len(login).to_bytes(2, "big") + login)
                        if channel.recv(1) != b"\x01":
                            raise ValueError("Fresh pairing after restore failed")
                        channel.sendall(b'{"op":"attach","platform":"linux","project":1,"id":1}\n')
                        with channel.makefile("rb") as stream:
                            if stream.read(2) != b"\0\0":
                                raise ValueError("Unexpected addresses after local restore")
                            for line in stream:
                                event = json.loads(line)
                                if event.get("event") == "history":
                                    if event["active"] != 1 or "restored-reply" not in json.dumps(event["turns"]):
                                        raise ValueError("Missing restored conversation")
                                    return
                        raise ValueError("No restored history")
                    if version or channel.selected_alpn_protocol() or channel.recv(1):
                        raise ValueError("Wrong release accepted")
            except ssl.SSLError:
                if version != "other-preview" or alerts != [120]:  # no_application_protocol (RFC 8446 §6)
                    raise


@contextmanager
def local_server(binary, folder, *, restored=None):
    home = folder / "profile"
    home.mkdir()
    data = restored or folder / "service"
    if not restored:
        data.mkdir()
    isolated = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "COMSPEC", "PATHEXT") if k in os.environ}
    isolated.update(TEMP=str(folder), TMP=str(folder), TMPDIR=str(folder), HOME=str(folder),
                    USERPROFILE=str(folder), CODEX_HOME=str(home), PA_CODEX_HOME=str(home),
                    PATH=str(folder), LANG="C.UTF-8")
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        address = "127.0.0.1:" + str(listener.getsockname()[1])
    process = subprocess.Popen([binary, "--listen", data, address], env=isolated, cwd=folder,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(350):
            if process.poll() is not None:
                raise RuntimeError("Isolated service exited during startup")
            if (data / "server.der").exists() and (data / "owner.addr").exists():
                break
            time.sleep(.05)
        else:
            raise TimeoutError("Isolated service did not start")
        if sys.platform.startswith("linux"):
            terminal_samples(binary, data, address, folder, isolated)
        invitation = subprocess.check_output([binary, "--invite", data, address], cwd=folder,
                                             env=isolated, timeout=15, text=True).strip()
        if not invitation.startswith("pa1 " + address + " "):
            raise ValueError("Wrong invitation endpoint")
        check_release_boundary(address, data, invitation if restored else None)
        ticket = folder / "pair.pa1"
        ticket.write_text(invitation, "utf8")
        yield ticket
    finally:
        if process.poll() is None:
            process.terminate()
        process.wait(timeout=15)


def suite(args, env, expected, required):
    cmd = ["cargo", "test", "--locked", *args, "--"]
    names = subprocess.check_output([*cmd, "--ignored", "--list"], env=env, cwd=ROOT, text=True)
    ignored = {line.split(": ")[0].split("::")[-1] for line in names.splitlines() if line.endswith(": test")}
    if ignored != set(expected):
        raise ValueError(f"Review changed opt-in tests first: {ignored}")
    result = subprocess.run([*cmd, "--include-ignored", "--format", "pretty"], cwd=ROOT, env=env,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    text = result.stdout.decode("utf8", "replace")
    check = re.search(r"test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; 0 filtered out", text)
    ran = {line.removeprefix("test ").split(" ... ")[0].split("::")[-1]
           for line in text.splitlines() if line.endswith(" ... ok")}
    missing = (set(expected) | set(required)) - ran
    if result.returncode or not check or missing:
        print(text[-8000:])
        raise RuntimeError(f"Test failure or missing cases: {sorted(missing)}")
    print(args[-1], "passed", check[1], "with no skips", flush=True)


def service_tools():
    """Run discovery once and require successful execution of the cross-process cases."""
    import unittest

    if sys.platform != "linux" or not os.environ.get("PA_TEST_NATIVE_EXECUTOR"):
        raise ValueError("Set PA_TEST_NATIVE_EXECUTOR to a matching Linux service")
    required = {
        "test_device.PairedWorker.test_same_label_revocation_and_recovery",
        "test_remote_handoff.RemoteHandoff.test_project_handoff_interrupted_then_explicit_new_turn",
        "test_pa_maintenance_portable.Portable.test_interrupted_followups_have_their_own_sender_and_reviewable_scope",
        "test_pa_maintenance.Recovery.test_late_part_after_purge_never_reaches_storage_or_copies",
        "test_pa_maintenance.Recovery.test_trash_pauses_upload_and_restore_allows_resuming_the_same_bytes",
        "test_chat_documents.ChatDocuments.test_purging_a_contributor_keeps_accepted_versions_and_the_same_print",
        "test_chat_documents.ChatDocuments.test_purging_the_creator_then_last_editor_leaves_a_private_manuscript",
        "test_chat_documents.ChatDocuments.test_purging_project_preserves_only_existing_entries",
        "test_chat_documents.ChatDocuments.test_reusing_one_historical_part_preserves_the_other_edits_and_print",
        "test_chat_documents.ChatDocuments.test_another_editor_can_change_the_same_part_while_history_is_open",
        "test_host_setup.HostSetup.test_first_enable_failure_restores_running_host_without_leaving_autostart",
        "test_host_setup.HostSetup.test_failed_enable_preserves_previous_unit_and_manager_state",
        "test_host_setup.HostSetup.test_accepted_restart_without_a_server_restores_manual_host",
        "test_host_setup.HostSetup.test_accepted_restart_without_a_server_restores_the_enabled_service",
        "test_host_setup.HostSetup.test_accepted_restore_without_a_server_reports_incomplete_recovery",
    }

    class Result(unittest.TextTestResult):
        def addSuccess(self, test):
            required.discard(test.id())
            super().addSuccess(test)

    tests = unittest.defaultTestLoader.discover(str(ROOT / "tools"))
    result = unittest.TextTestRunner(resultclass=Result).run(tests)
    if not result.wasSuccessful() or required:
        raise RuntimeError(f"Service tool tests failed or required cases did not pass: {sorted(required)}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--font", type=Path)
    only = parser.add_mutually_exclusive_group()
    only.add_argument("--versions-only", action="store_true")
    only.add_argument("--service-only", action="store_true")
    only.add_argument("--tools-only", action="store_true")
    args = parser.parse_args()
    check_versions()
    if args.versions_only:
        return
    if args.tools_only:
        service_tools()
        return
    temp = ROOT / "target/test-tmp" if os.name == "nt" else Path(tempfile.gettempdir())
    temp.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=temp) as tmp:
        folder = Path(tmp)
        env = dict(os.environ, TEMP=tmp, TMP=tmp, TMPDIR=tmp, CARGO_TERM_COLOR="never")
        if sys.platform.startswith("linux"):
            env["PA_TEST_SANDBOX"] = "1"
            suite(SERVICE, env, ["large_utf8_tail", "held_out_positions_can_disprove_a_successful_fit"], [
                "a_project_finding_uses_relevant_sibling_evidence_without_opening_private_chat",
                "first_phone_needs_no_attached_client",
                "stop_covers_worker_before_parent_death_handler_is_ready", "isolated_python_with_cancellation",
                "real_inputs_results_and_cancellation", "workbook_after_restart_keeps_sheet_and_cell_addresses",
                "concurrent_indexer_does_not_hide_material_or_lose_its_source",
                "concurrent_indexer_does_not_drop_calculated_output",
                "concurrent_indexer_does_not_disconnect_a_completing_turn",
                "separate_tasks_deduplicate_snapshots_and_survive_reopen",
                "foreign_store_is_refused_before_any_write",
                "even_the_same_schema_from_a_different_preview_is_not_reused",
                "a_watched_lab_can_learn_twice_without_another_message",
                "opened_finding_keeps_the_sidebar_dot_until_its_last_result_is_read",
                "a_late_answer_never_overrides_a_stop_takeover_revocation_or_missing_source",
                "a_correction_distinguishes_knowledge_date_from_effective_time",
                "public_estimates_require_matching_lines_and_closed_cases_keep_their_receipts",
                "stale_edit_becomes_a_review_and_independent_changes_survive",
                "discussion_purge_preserves_merged_history_and_exact_print_after_restart",
                "every_order_of_two_editor_purges_and_project_removal_preserves_the_book",
                "deleting_creator_uses_an_existing_editor_not_a_reader",
                "purge_preserves_only_existing_document_editors_and_readers",
                "disconnected_upload_does_not_block_purge_or_accept_late_bytes",
                "aborted_completed_and_abandoned_uploads_reject_more_blocks",
                "stalled_download_allows_another_device_and_owner_to_finish_first",
                "queued_slice_is_rechecked_after_deletion_and_cannot_leak_to_another_device",
                "reading_a_handoff_leaves_a_scoped_reference_but_never_an_assignment",
                "an_instruction_inside_a_forward_cannot_use_foreground_edit_tools",
                "a_late_upload_cannot_revive_an_expired_exam_in_either_registration_order",
                "a_negated_sheet_limit_never_triggers_a_duplex_revision",
                "a_spoken_two_sided_rule_creates_a_separate_sheet_only_when_assigned",
                "another_project_can_ask_but_only_the_answered_turn_can_use_the_method",
                "a_personal_taste_cannot_prove_or_overrule_an_error",
                "a_version_leads_only_to_real_uses_and_to_traceable_dependencies",
                "from_old_error_to_corrected_method_in_a_new_project",
                "restored_plans_remain_visible_but_only_a_current_owner_can_restart",
                "a_project_can_check_an_accepted_update_without_replaying_a_stopped_task",
                "a_later_question_about_a_reused_correction_stays_a_question",
                "manual_review_reports_result_files_without_reading_or_resurrecting_them",
                "an_acknowledged_correction_survives_stop_and_rebuild_without_resuming_work",
                "pending_answer_precedes_separate_results_only_on_first_open",
                "real_trials_accept_both_field_and_dictionary_access",
                "repeated_measurements_report_the_range_without_selecting_a_winner",
            ])
        elif args.service_only:
            raise ValueError("The full service suite requires Linux")
        suite([*SERVICE[:2], "--test", "service_probe"], env, [],
              ["timeout_offers_recheck_without_starting_or_reconfiguring_the_owner"])
        if args.service_only:
            return
        env["READING_FONT"] = str(font(args.font or folder / "NotoSansSC.ttf"))
        subprocess.run(["cargo", "build", "--locked", *SERVICE], check=True, env=env, cwd=ROOT)
        target = (ROOT / env.get("CARGO_TARGET_DIR", "target")).resolve()
        binary = target / "debug" / ("agent-chat-service.exe" if os.name == "nt" else "agent-chat-service")
        if subprocess.check_output([binary, "--version"], text=True).strip() != VERSION:
            raise RuntimeError("Incorrect service binary")
        # Compile before issuing a short-lived, single-use invitation.
        subprocess.run(["cargo", "test", "--locked", *SLINT, "--no-run"], check=True, env=env, cwd=ROOT)
        suite([*SLINT[:2], "--test", "document_deletion"], env, [],
              ["deletion_buttons_send_the_exact_confirmed_revision"])
        with local_server(binary, folder) as ticket:
            env["PA_PAIR_TEST_FILE"] = str(ticket)
            if sys.platform.startswith("linux"):
                env["PA_TERMINAL_TEST"] = str(folder)
            suite(SLINT, env, ["invite_modes_share_one_grant", "host_font_covers_nested_text_and_keeps_real_math"],
                  ["page_field_keeps_focus_when_the_keyboard_appears", "task_usage_is_separate_from_the_thread_total",
                   "scrolling_and_matching_receipts_do_not_block_reconnect", "print_download_waits_for_the_picker",
                   "history_reuse_requires_review_and_keeps_the_current_protection",
                   "segmented_address_takes_digits_and_paste_without_submitting",
                   "shortcuts_offer_a_draft_only_and_preserve_pending_questions",
                   "discussion_formats_examples_but_copies_source_and_never_formats_edits",
                   "reopening_a_long_discussion_shows_the_latest_answer_from_its_start",
                   "endpoint_never_guesses_ambiguous_digits_or_accepts_an_invalid_paste",
                   "latest_page_survives_reconnect_without_turning_a_notification_into_latest",
                   "cold_latest_requests_the_same_page_and_never_marks_an_older_page_read",
                   "offline_latest_applies_only_to_the_same_answer_after_reconnection",
                   "no_target_distinguishes_the_lowest_reading_from_a_better_result"])


if __name__ == "__main__":
    main()
