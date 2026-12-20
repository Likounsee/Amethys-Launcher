#!/usr/bin/env python3
"""Generate all 78 localized Amethys Launcher HTML email templates."""
import html, json
from pathlib import Path
ROOT = Path(__file__).resolve().parent
CATALOG = json.loads((ROOT / "catalog.json").read_text(encoding="utf-8"))
KINDS = ["verify", "reset", "change", "device", "security", "notice"]
NAMES = dict(zip(KINDS, CATALOG["template_files"]))
def render(locale, kind, lang, message):
    e = lambda value: html.escape(value, quote=True)
    label = e(message["label"])
    dynamic = {
      "verify": '<div style="font:700 11px Arial,sans-serif;letter-spacing:2px;color:#c9b3d2;text-transform:uppercase">'+label+'</div><div style="padding-top:10px;font:700 32px Arial,sans-serif;letter-spacing:8px;color:#f7f2fa">{{verification_code}}</div>',
      "change": '<div style="font:700 11px Arial,sans-serif;letter-spacing:2px;color:#c9b3d2;text-transform:uppercase">'+label+'</div><div style="padding-top:10px;font:700 32px Arial,sans-serif;letter-spacing:8px;color:#f7f2fa">{{verification_code}}</div>',
      "reset": '<a href="{{reset_url}}" style="display:inline-block;padding:14px 24px;border-radius:8px;background:#b84ecb;color:#ffffff;text-decoration:none;font:700 14px Arial,sans-serif">'+label+'</a>',
      "device": '<p style="color:#f7f2fa">{{device_name}} · {{operating_system}}</p><p style="color:#b1a6b8">{{login_date}} · {{location}}</p>',
      "security": '<p style="color:#f7f2fa">{{event_title}}</p><p style="color:#b1a6b8">{{event_date}}</p><p style="color:#b1a6b8">{{event_details}}</p><p style="color:#f0b5e7">{{recommended_action}}</p>',
      "notice": '<p style="color:#f7f2fa">{{notification_title}}</p><p style="color:#b1a6b8">{{notification_body}}</p><p><a href="{{action_url}}" style="color:#eaa0df">{{action_label}}</a></p>'
    }[kind]
    if kind in ("verify", "change"):
        dynamic = '<table role="presentation" width="100%" cellpadding="0" cellspacing="0"><tr><td align="center" style="padding:20px 16px;background:#211829;border:1px solid #49334f;border-radius:12px">'+dynamic+'</td></tr></table>'
    elif kind == "reset":
        dynamic = '<div style="text-align:center;padding:14px 0">'+dynamic+'</div>'
    else:
        dynamic = '<div style="padding:18px;background:#211829;border:1px solid #38283f;border-radius:10px">'+dynamic+'</div>'
    return f'''<!doctype html>
<html lang="{locale}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="dark"><title>{e(message["subject"])}</title></head>
<body style="margin:0;padding:0;background:#0d0a11;color:#f7f2fa;font-family:Arial,Helvetica,sans-serif">
<div style="display:none;font-size:1px;color:#0d0a11;line-height:1px;max-height:0;max-width:0;opacity:0;overflow:hidden">{e(message["intro"])}</div>
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" bgcolor="#0d0a11"><tr><td align="center" style="padding:32px 12px">
<table role="presentation" width="600" cellpadding="0" cellspacing="0" border="0" style="width:100%;max-width:600px;background:#191420;border:1px solid #38283f;border-radius:16px">
<tr><td height="5" bgcolor="#b84ecb" style="height:5px;background:#b84ecb;background-image:linear-gradient(90deg,#e45bd4,#9b63e9)"></td></tr>
<tr><td align="center" style="padding:28px 24px 18px"><table role="presentation" cellpadding="0" cellspacing="0"><tr><td width="42" height="42" align="center" bgcolor="#382044" style="width:42px;height:42px;border:1px solid #9b63e9;border-radius:12px;color:#f0b5e7;font:bold 25px Arial">A</td><td style="padding-left:12px;color:#f7f2fa;font:bold 19px Arial;letter-spacing:1px">AMETHYS</td></tr></table><div style="padding-top:5px;color:#c99bdd;font:bold 9px Arial;letter-spacing:4px">LAUNCHER</div></td></tr>
<tr><td style="padding:14px 32px 30px"><h1 style="margin:0 0 14px;color:#f7f2fa;font:bold 25px/1.3 Arial;text-align:center">{e(message["title"])}</h1><p style="margin:0 0 24px;color:#b1a6b8;font:15px/1.65 Arial;text-align:center">{e(message["intro"])}</p>{dynamic}<p style="margin:22px 0 0;color:#b1a6b8;font:13px/1.6 Arial;text-align:center">{e(message["expiry"])}</p><p style="margin:14px 0 0;color:#807588;font:12px/1.6 Arial;text-align:center">{e(message["warning"])}</p></td></tr>
<tr><td align="center" style="padding:18px 24px 24px;border-top:1px solid #38283f;color:#807588;font:11px/1.6 Arial">Amethys Launcher · {locale}<br>© Amethys Launcher</td></tr></table></td></tr></table></body></html>'''
def main():
    count = 0
    for locale, language in CATALOG["locales"].items():
        for kind in KINDS:
            output = ROOT / locale / (NAMES[kind] + ".html")
            output.parent.mkdir(parents=True, exist_ok=True)
            output.write_text(render(locale, kind, language, CATALOG["messages"][language][kind]), encoding="utf-8")
            count += 1
    print(f"Generated {count} HTML templates for {len(CATALOG['locales'])} locales.")
if __name__ == "__main__":
    main()
