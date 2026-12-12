"""Local SMTP debug server for testing email sending."""

import email
import os
from datetime import datetime

from aiosmtpd.controller import Controller
from aiosmtpd.smtp import AuthResult, LoginPassword


def authenticator(_server, _session, _envelope, _mechanism, auth_data):
    assert isinstance(auth_data, LoginPassword)
    return AuthResult(success=True)


class Handler:
    def __init__(self, outdir: str = "emails"):
        self.outdir = outdir
        os.makedirs(self.outdir, exist_ok=True)
        self.counter = 0

    async def handle_DATA(self, _server, _session, envelope):
        self.counter += 1
        stamp = datetime.now().strftime("%Y%m%d-%H%M%S")

        # envelope.content is the raw RFC 822 message — parse it.
        msg = email.message_from_bytes(envelope.content)

        # Save the decoded HTML body.
        html_body = None
        if msg.is_multipart():
            for part in msg.walk():
                if part.get_content_type() == "text/html":
                    html_body = part.get_payload(decode=True).decode(
                        part.get_content_charset() or "utf-8",
                        errors="replace",
                    )
                    break
        else:
            html_body = msg.get_payload(decode=True).decode(
                msg.get_content_charset() or "utf-8",
                errors="replace",
            )

        path = os.path.join(self.outdir, f"{stamp}-{self.counter}.html")
        with open(path, "w", encoding="utf-8") as f:
            f.write(html_body or "(no HTML body found)")

        # Also save the raw message for headers/debugging.
        raw_path = os.path.join(self.outdir, f"{stamp}-{self.counter}.eml")
        with open(raw_path, "wb") as f:
            f.write(envelope.content)

        print(f"[{self.counter}] {envelope.mail_from} -> {envelope.rcpt_tos}")
        print(f"    html: {path}")
        print(f"    raw:  {raw_path}")
        return "250 OK"


controller = Controller(
    Handler(),
    hostname="localhost",
    port=1025,
    authenticator=authenticator,
    auth_required=True,
    auth_require_tls=False,
)
controller.start()
print("SMTP debug server running on localhost:1025")
print("Emails saved to ./emails/*.html — open in a browser.")
_ = input("Press Enter to stop...\n")
controller.stop()
