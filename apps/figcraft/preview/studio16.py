"""Trusted responsive UI templates for the offline study renderer."""
import base64
import html
import json
import re
from functools import lru_cache
from pathlib import Path

HOME = Path(__file__).resolve().parent
LIB = HOME / "studio16"
CATEGORIES = ("analytics", "members", "learning", "profile", "hospitality", "commerce", "general")
DIRECTIONS = ("editorial", "studio", "bold")
TYPES = ("modern", "editorial", "humanist")
COLORS = ("background", "surface", "ink", "muted", "accent", "accentSoft")
CSP = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none'"
LIMIT = 1_500_000

def e(value):
    return html.escape(str(value), quote=True)

def label(value, limit):
    if not isinstance(value, str) or not value.strip() or len(value) > limit:
        raise ValueError("Missing or oversized study text")
    return value.strip()

def parse_studies(source):
    source = source.strip()
    if source.startswith("```json\n") and source.endswith("\n```"):
        source = source[8:-4].strip()
    data = json.loads(source)
    if not isinstance(data, dict) or data.get("category") not in CATEGORIES:
        raise ValueError("Unknown study category")
    result = {"category": data["category"], "locale": data.get("locale", "th")}
    if result["locale"] not in ("th", "en"):
        raise ValueError("Unsupported study locale")
    for key, limit in (("brand", 48), ("heading", 95), ("subheading", 180), ("primaryAction", 48)):
        result[key] = label(data.get(key), limit)
    studies = data.get("studies")
    if not isinstance(studies, list) or len(studies) != 3:
        raise ValueError("Exactly three studies required")
    result["studies"] = []
    for study in studies:
        if not isinstance(study, dict) or study.get("direction") not in DIRECTIONS or study.get("type") not in TYPES:
            raise ValueError("Invalid study direction or typography")
        palette = study.get("palette")
        if not isinstance(palette, dict) or any(not isinstance(palette.get(k), str) or not re.fullmatch(r"#[0-9a-fA-F]{6}", palette[k]) for k in COLORS):
            raise ValueError("Palette must contain six hex colors")
        result["studies"].append(dict(direction=study["direction"], type=study["type"],
            name=label(study.get("name"), 80), intent=label(study.get("intent"), 600),
            palette={k: palette[k] for k in COLORS}))
    if {item["direction"] for item in result["studies"]} != set(DIRECTIONS):
        raise ValueError("Three distinct composition directions required")
    return result

@lru_cache(maxsize=20)
def asset(path, mime):
    return f"data:{mime};base64," + base64.b64encode(path.read_bytes()).decode() if path.is_file() else ""

def img(file, alt):
    uri = asset(LIB / "media" / (file + ".jpg"), "image/jpeg")
    return f'<img src="{uri}" alt="{e(alt)}">' if uri else '<div class="photo-placeholder"></div>'

def font_css(typography):
    result = ""
    for name, weight in (("Regular",400),("SemiBold",600),("Bold",700)):
        src = asset(HOME / "design-fonts" / (name + ".ttf"), "font/ttf")
        if src:
            result += f"@font-face{{font-family:Body;src:url({src});font-weight:{weight}}}"
    name = {"editorial": "NotoSerifThai", "modern": "NotoSansThai", "humanist": "Sarabun"}[typography]
    src = asset(LIB / "fonts" / (name + ".ttf"), "font/ttf")
    if src:
        result += f"@font-face{{font-family:Display;src:url({src});font-weight:100 900}}"
    return result

def page_head(title, css, locale="th"):
    return f'<!doctype html><html lang="{locale}"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="{CSP}"><title>{e(title)}</title><style>{css}</style>'

def local(d, th, en):
    return th if d["locale"] == "th" else en

def button(text, kind="outline"):
    return f'<button class="{kind}">{e(text)}</button>'

def head(d, tag):
    return f'<div class="pagehead"><div><div class="eyebrow">{e(tag)}</div><h1>{e(d["heading"])}</h1><p>{e(d["subheading"])}</p></div>{button(d["primaryAction"],"primary")}</div>'

def progress(value):
    return f'<span class="progress"><i style="width:{int(value)}%"></i></span>'

def person(initial, name, sub, tone=0):
    return f'<div class="person"><span class="avatar a{tone%4}">{e(initial)}</span><div><b>{e(name)}</b><small>{e(sub)}</small></div></div>'

def people(d):
    t = lambda th,en: local(d,th,en)
    return [("ก",t("กนกวรรณ ตั้งใจ","Kanokwan Tangjai"),"kanok@example.com", "Marketing",24),("น",t("ณัฐพล ชาญกิจ","Nattapol Chankit"),"nat@example.com","Operations",42),("ส",t("สุพัตรา วงศ์ดี","Supatra Wongdee"),"supatra@example.com","People",56),("พ",t("พิมพ์ชนก สุขใจ","Pimchanok Sukjai"),"pim@example.com","Design",84),("ธ",t("ธนา พรดี","Thana Porndee"),"thana@example.com","Finance",72)]

def analytics(d):
    t = lambda th,en: local(d,th,en)
    cards = "".join(f'<div class="metric"><small>{e(x)}</small><strong>{v}</strong><span>{e(n)}</span></div>' for x,v,n in [(t("สมาชิกทั้งหมด","Team members"),"48",t("+4 เดือนนี้","+4 this month")),(t("กำลังเรียน","In progress"),"32",t("จากทั้งหมด 48 คน","Of 48 people")),(t("เรียนสำเร็จ","Completed"),"82%",t("↑ 12% จากเดือนก่อน","↑ 12% vs last month"))])
    bars = "".join(f'<div class="barcol"><div class="bar" style="height:{b}px"><i style="height:{int(b*.65)}px"></i></div><small>{lab}</small></div>' for lab,b in zip(t("จ. อ. พ. พฤ. ศ. ส. อา.","M T W Th F Sa Su").split(),[90,145,120,188,167,211,155]))
    rows = "".join(f'<div class="follow-row">{person(a,n,dept,i)}<div class="rowprogress">{progress(v)}<small>{v}%</small></div>{button(t("แจ้งเตือน","Remind"))}</div>' for i,(a,n,email,dept,v) in enumerate(people(d)[:3]))
    return head(d,t("ภาพรวมทีม / รายงาน","Team / Overview"))+f'<div class="metrics">{cards}</div><div class="dashboard-grid"><section class="panel chart"><div class="sectionheading"><div><h2>{t("ความคืบหน้าการเรียน","Learning progress")}</h2><small>{t("กิจกรรม 7 วันที่ผ่านมา","Activity in the past 7 days")}</small></div>{button(t("สัปดาห์นี้ ⌄","This week ⌄"))}</div><div class="plot"><div class="ticks"><small>100%</small><small>75%</small><small>50%</small><small>25%</small><small>0%</small></div><div class="bars">{bars}</div></div><div class="legend"><i></i>{t("เรียนสำเร็จ","Completed")} <i></i>{t("กำลังเรียน","In progress")}</div></section><section class="panel insight"><small>{t("เป้าหมายประจำเดือน","Monthly goal")}</small><div class="donut"><strong>82<span>%</span></strong></div><h2>{t("ใกล้ถึงเป้าหมายแล้ว","Almost there")}</h2><small>{t("อีก 9 คนจะถึงเป้าหมายทีม","9 more members to reach the goal")}</small></section></div><section class="panel follow"><div class="sectionheading"><h2>{t("สมาชิกที่ต้องติดตาม","Needs attention")}</h2><span class="pill">{t("3 คน","3 members")}</span></div>{rows}</section>'

def members(d):
    t = lambda th,en: local(d,th,en)
    roles = [t("ผู้จัดการ","Manager"),t("สมาชิก","Member"),t("สมาชิก","Member"),t("ผู้ดูแลระบบ","Admin"),t("สมาชิก","Member")]
    rows = "".join(f'<div class="member-row"><span class="checkbox">□</span>{person(a,n,email,i)}<span class="role">{roles[i]}</span><span class="status {"inactive" if i>2 else ""}">● {t("ใช้งาน","Active") if i<3 else t("รอเข้าร่วม","Invited")}</span>{button(t("แก้ไข","Edit")+" ↗","outline edit")}</div>' for i,(a,n,email,dept,v) in enumerate(people(d)))
    summary = f'<div class="people-summary"><div><strong>48</strong><small>{t("สมาชิกทั้งหมด","All members")}</small></div><div><strong>36</strong><small>{t("กำลังใช้งาน","Active")}</small></div><div><strong>12</strong><small>{t("รอเข้าร่วม","Invited")}</small></div></div>'
    return head(d,t("องค์กร / สมาชิก","Organization / Members"))+summary+f'<section class="panel table"><div class="sectionheading"><h2>{t("รายชื่อสมาชิก","Member directory")}</h2><small>{t("48 รายการ","48 results")}</small></div><div class="toolbar"><div class="search">⌕ {t("ค้นหาชื่อหรืออีเมล","Search name or email")}</div>{button(t("ทุกสถานะ ⌄","All statuses ⌄"))}{button(t("บทบาท ⌄","Role ⌄"))}</div><div class="member-row tablehead"><span>□</span><span>{t("ชื่อสมาชิก","Member")}</span><span>{t("บทบาท","Role")}</span><span>{t("สถานะ","Status")}</span><span></span></div>{rows}<div class="tablefooter"><small>{t("แสดง 1–5 จาก 48 คน","Showing 1–5 of 48")}</small><span>‹ &nbsp; 1 &nbsp; 2 &nbsp; 3 &nbsp; ›</span></div></section>'

def profile(d):
    t = lambda th,en: local(d,th,en)
    fields = [(t("ชื่อ–นามสกุล","Full name"),t("พิมพ์ชนก สุขใจ","Pimchanok Sukjai")),(t("อีเมล","Email"),"pimchanok@example.com"),(t("ตำแหน่งงาน","Job title"),t("ผู้จัดการฝ่ายบุคคล","People manager")),(t("แผนก","Department"),t("ทรัพยากรบุคคล","People & culture"))]
    form = "".join(f'<label>{e(k)}<input value="{e(v)}"></label>' for k,v in fields)
    tags = [t("ภาวะผู้นำ","Leadership"),t("การสื่อสาร","Communication"),t("การออกแบบ","Design"),t("เทคโนโลยี","Technology"),t("การจัดการทีม","Team management"),t("การวิเคราะห์ข้อมูล","Analytics")]
    choices = "".join(button(("✓ " if i in (0,3,4) else "+ ")+x,"chosen" if i in (0,3,4) else "outline") for i,x in enumerate(tags))
    return head(d,t("บัญชีของฉัน","My account"))+f'<div class="profile-grid"><section class="panel personal"><div class="portrait"><span class="avatar a1">พ</span></div><h2>{t("พิมพ์ชนก สุขใจ","Pimchanok Sukjai")}</h2><small>{t("ผู้จัดการฝ่ายบุคคล","People manager")}</small>{button(t("เปลี่ยนรูปโปรไฟล์","Change photo"))}<hr><small>{t("สมาชิกตั้งแต่ ก.ย. 2567","Member since Sep 2024")}</small><p>{t("ข้อมูลนี้ช่วยให้เพื่อนร่วมทีมรู้จักคุณมากขึ้น","This information helps teammates get to know you.")}</p></section><section class="panel profile-form"><h2>{t("ข้อมูลส่วนตัว","Personal information")}</h2><div class="fields">{form}</div><hr><h2>{t("ความสนใจของคุณ","Your interests")}</h2><p>{t("เลือกหัวข้อที่สนใจเพื่อรับคำแนะนำคอร์สที่เหมาะกับคุณ","Choose topics to personalize your recommendations.")}</p><div class="taglist">{choices}</div><div class="actions">{button(t("ยกเลิก","Cancel"))}{button(d["primaryAction"],"primary")}</div></section></div>'

def credit(photo):
    return '<small class="credit">Photo: ESO/M.Zamani</small>' if photo == "team" else ""

def learning(d):
    t = lambda th,en: local(d,th,en)
    courses = [("team",t("สื่อสารอย่างมีประสิทธิภาพ","Effective communication"),"4.8",t("8 บทเรียน · 45 นาที","8 lessons · 45 min")),("safety",t("ความปลอดภัยในองค์กร","Workplace safety"),"4.9",t("6 บทเรียน · 30 นาที","6 lessons · 30 min")),("workspace",t("ออกแบบวิธีทำงานให้ดีขึ้น","Design your workday"),"4.7",t("5 บทเรียน · 40 นาที","5 lessons · 40 min"))]
    items = "".join(f'<article class="course">{img(photo,title)}<div><small>★ {rating}</small><h3>{e(title)}</h3><small>{e(meta)}</small>{credit(photo)}<div class="course-actions">{button(t("ดูรายละเอียด","Details"))}{button("♡")}</div></div></article>' for photo,title,rating,meta in courses)
    return head(d,t("พื้นที่การเรียนรู้","Learning space"))+f'<div class="learning-grid"><section class="resume"><div><div class="eyebrow">{t("เรียนต่อจากครั้งล่าสุด","Pick up where you left off")}</div><h2>{t("ภาวะผู้นำในโลกการทำงานใหม่","Leadership for a changing world")}</h2><small>{t("บทที่ 4 จาก 6 · เหลือ 18 นาที","Lesson 4 of 6 · 18 min left")}</small>{progress(67)}<small>67% {t("สำเร็จ","complete")}</small>{button(d["primaryAction"],"primary")}</div>{img("workspace","Learning workspace")}</section><section class="panel streak"><div class="eyebrow">{t("ความสม่ำเสมอ","Learning streak")}</div><strong>5<span> {t("วัน","days")}</span></strong><div class="days">✓ &nbsp; ✓ &nbsp; ✓ &nbsp; ✓ &nbsp; ✓ &nbsp; ○ &nbsp; ○</div><p>{t("อีก 2 วันเพื่อเป้าหมายสัปดาห์นี้","Two days to reach your weekly goal")}</p></section></div><div class="sectionheading rec"><h2>{t("คอร์สแนะนำสำหรับคุณ","Recommended for you")}</h2><a>{t("ดูทั้งหมด","See all")} ↗</a></div><div class="courses">{items}</div>'

def hospitality(d):
    t = lambda th,en: local(d,th,en)
    rooms = [("suite",t("ห้องพักวิวภูเขา","Mountain View Suite"),"฿4,900",t("2 ท่าน · 48 ตร.ม.","2 guests · 48 sqm")),("villa",t("วิลล่าส่วนตัวท่ามกลางธรรมชาติ","Secluded Forest Villa"),"฿8,200",t("4 ท่าน · 92 ตร.ม.","4 guests · 92 sqm"))]
    cards = "".join(f'<article class="room">{img(photo,name)}<div><small>{e(meta)}</small><h3>{e(name)}</h3><div class="room-price"><b>{price}<small> / {t("คืน","night")}</small></b>{button(t("ดูห้องพัก","View room"))}</div></div></article>' for photo,name,price,meta in rooms)
    return f'<section class="hotel-hero"><div class="hero-copy"><div class="eyebrow">{t("พักผ่อนเหนือสายหมอก","Above the mist")}</div><h1>{e(d["heading"])}</h1><p>{e(d["subheading"])}</p>{button(d["primaryAction"],"primary")}</div>{img("summit","Mountain resort at dawn")}</section><div class="booking"><div><small>{t("เช็คอิน","Check in")}</small><b>19 {t("ธ.ค. 2569","Dec 2026")}</b></div><div><small>{t("เช็คเอาท์","Check out")}</small><b>21 {t("ธ.ค. 2569","Dec 2026")}</b></div><div><small>{t("ผู้เข้าพัก","Guests")}</small><b>2 {t("ผู้ใหญ่","adults")} ⌄</b></div>{button(d["primaryAction"],"primary")}</div><div class="sectionheading rec"><div><div class="eyebrow">{t("สัมผัสความสงบ","A quieter escape")}</div><h2>{t("ห้องพักที่คัดสรรเพื่อคุณ","Stay your way")}</h2></div><a>{t("ดูห้องทั้งหมด","Explore all rooms")} ↗</a></div><div class="rooms">{cards}</div>'

def commerce(d):
    t = lambda th,en: local(d,th,en)
    return head(d,t("สินค้า / คอลเลกชันใหม่","Shop / New collection"))+f'<section class="commerce-hero">{img("product","Curated lifestyle products")}<div><div class="eyebrow">{t("เลือกสรรอย่างตั้งใจ","Thoughtfully curated")}</div><h2>{t("รายละเอียดที่ทำให้ทุกวันพิเศษ","Everyday objects, extraordinary detail")}</h2><p>{t("ค้นพบไอเท็มสำหรับชีวิตประจำวัน","Explore objects made for everyday life.")}</p>{button(d["primaryAction"],"primary")}</div></section><div class="sectionheading rec"><h2>{t("สินค้ายอดนิยม","Best sellers")}</h2>{button(t("เรียงตาม ⌄","Sort by ⌄"))}</div><div class="courses">'+"".join(f'<article class="course">{img("product","Lifestyle product")}<div><h3>{t(th,en)}</h3><b>฿{price}</b><div class="course-actions">{button(t("ดูสินค้า","Details"))}{button("＋","primary")}</div></div></article>' for th,en,price in [("เซ็ตของใช้ประจำวัน","Everyday set","1,490"),("คอลเลกชันสตูดิโอ","Studio collection","890"),("ชุดของขวัญ","Gift collection","1,990")])+"</div>"

def general(d):
    return head(d,local(d,"พื้นที่ทำงาน","Workspace"))+f'<section class="commerce-hero">{img("workspace","Workspace")}<div><h2>{e(d["heading"])}</h2><p>{e(d["subheading"])}</p>{button(d["primaryAction"],"primary")}</div></section>'

TEMPLATES = dict(analytics=analytics,members=members,profile=profile,learning=learning,hospitality=hospitality,commerce=commerce,general=general)

def document(data, study):
    t=lambda th,en: local(data,th,en)
    category=data["category"]
    nav = {
        "analytics": (t("ภาพรวม","Overview"),t("สมาชิก","Members"),t("รายงาน","Reports")),
        "members": (t("สมาชิก","Members"),t("ทีม","Teams"),t("การตั้งค่า","Settings")),
        "profile": (t("โปรไฟล์","Profile"),t("การแจ้งเตือน","Notifications"),t("บัญชี","Account")),
        "learning": (t("หน้าหลัก","Home"),t("คอร์สของฉัน","My courses"),t("บันทึกไว้","Saved")),
        "hospitality": (t("ห้องพัก","Stay"),t("ประสบการณ์","Experiences"),t("ติดต่อ","Contact")),
        "commerce": (t("สินค้า","Shop"),t("คอลเลกชัน","Collections"),t("ตะกร้า","Bag")),
        "general": (t("หน้าหลัก","Home"),t("จัดการ","Manage"),t("บัญชี","Account"))
    }[category]
    links = "".join(f'<span class="{"active" if i==0 else ""}">{e(name)}</span>' for i,name in enumerate(nav))
    tokens = ":root{"+";".join("--"+key+":"+value for key,value in study["palette"].items())+"}"
    css = font_css(study["type"])+tokens+(LIB/"designs/interface.css").read_text()
    return page_head(study["name"],css,data["locale"])+f'<body class="{study["direction"]} {category}"><div class="shell"><nav class="nav"><div class="brand"><span class="brandmark">✳</span>{e(data["brand"])}</div><div class="navlinks">{links}</div><span class="account">พ</span></nav><main class="main">{TEMPLATES[category](data)}</main></div></body>'

def capture(browser, markup, width, height, *, screenshot_type="png"):
    page = browser.new_page(viewport={"width":width,"height":height}, reduced_motion="reduce", service_workers="block",accept_downloads=False)
    try:
        page.route("**/*", lambda route: route.abort())
        page.set_default_timeout(6500)
        page.set_content(markup)
        page.evaluate("document.fonts.ready")
        page.wait_for_timeout(90)
        kwargs={"quality":88} if screenshot_type=="jpeg" else {}
        return page.screenshot(type=screenshot_type, animations="disabled", **kwargs)
    finally:
        page.close()

def uri(content,mime="image/jpeg"):
    return f"data:{mime};base64,"+base64.b64encode(content).decode()

def sheet(browser, data, study, screens, limit=LIMIT):
    title=e(study["name"])
    css=font_css("modern")+"""*{box-sizing:border-box}body{margin:0;background:#eeeee9;color:#1e2b29;font:15px Body,Arial,sans-serif;padding:26px}header{display:flex;justify-content:space-between;align-items:end;margin-bottom:17px}h1{margin:0;font-size:25px;letter-spacing:-.04em}small{font-size:13px;color:#59635f}.screens{display:flex;gap:18px;align-items:start}.screens div{min-width:0}.screens .desktop{width:76%}.screens .mobile{width:24%}.screens img{display:block;width:100%;border:1px solid #a8b2aa;border-radius:7px}.caption{margin:0 0 6px;font-size:12px;font-weight:600;text-transform:uppercase;letter-spacing:1px;color:#59635f}.colors{display:flex;gap:6px}.colors i{height:18px;width:26px;border:1px solid #0002;border-radius:4px}"""
    swatches="".join(f'<i style="background:{value}"></i>' for value in study["palette"].values())
    body=f'<header><div><small>{e(data["brand"])} · {e(study["direction"].title())}</small><h1>{title}</h1></div><div class="colors">{swatches}</div></header><div class="screens"><div class="desktop"><p class="caption">Desktop</p><img src="{uri(screens[0])}"></div><div class="mobile"><p class="caption">Mobile</p><img src="{uri(screens[1])}"></div></div>'
    markup=page_head(study["name"],css)+body
    for width in (1520,1320,1120,900,720,580,460):
        out=capture(browser,markup,width,int(width*.78)+76)
        if len(out)<=limit:
            return out
    raise ValueError("Study sheet exceeds image budget")

def triptych(browser, sheets, limit=LIMIT):
    css="*{box-sizing:border-box}body{margin:0;background:#d5dad4;padding:14px;display:flex;gap:9px;align-items:start}img{width:calc((100% - 18px)/3);height:auto;border-radius:5px}"
    markup=page_head("Three study directions",css)+"".join(f'<img src="{uri(content,"image/png")}">' for content in sheets)
    for width in (1740,1500,1260,1080,850,700):
        out=capture(browser,markup,width,int(width*.32)+22)
        if len(out)<=limit:
            return out
    raise ValueError("Comparison sheet exceeds image budget")

def render_studies(browser, root):
    root=Path(root)
    data=parse_studies((root/"Studies.md").read_text())
    sheets=[]
    for i,study in enumerate(data["studies"],1):
        doc=document(data,study)
        screens=[capture(browser,doc,1280,1130,screenshot_type="jpeg"),capture(browser,doc,390,1190,screenshot_type="jpeg")]
        out=sheet(browser,data,study,screens)
        sheets.append(out)
        (root/f"Study{i}.png").write_bytes(out)
        spec={k:v for k,v in data.items() if k!="studies"}|study
        (root/f"Study{i}.json").write_text(json.dumps(spec,ensure_ascii=False,indent=2))
    (root/"Studies.png").write_bytes(triptych(browser,sheets))
