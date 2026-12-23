import json
import unittest

import studio16


def sample(category="analytics"):
    palette = dict(zip(studio16.COLORS, ["#ffffff","#ffffff","#222222","#555555","#345678","#e1e7ee"]))
    return {"category": category, "locale":"th", "brand":"ทดสอบ",
            "heading":"หัวข้อ", "subheading":"รายละเอียด", "primaryAction":"ดำเนินการ",
            "studies":[{"name":direction,"direction":direction,"type":"modern",
                       "intent":"Task-focused preview","palette":dict(palette)}
                       for direction in studio16.DIRECTIONS]}


class StudyProtocolTests(unittest.TestCase):
    def test_raw_and_fenced_documents(self):
        raw = json.dumps(sample())
        self.assertEqual(studio16.parse_studies(raw), studio16.parse_studies("```json\n"+raw+"\n```"))

    def test_rejects_untrusted_css_and_duplicate_directions(self):
        data = sample()
        data["studies"][0]["palette"]["accent"] = "#fff;url(https://example.com)"
        with self.assertRaises(ValueError):
            studio16.parse_studies(json.dumps(data))
        data = sample()
        data["studies"][1]["direction"] = data["studies"][0]["direction"]
        with self.assertRaises(ValueError):
            studio16.parse_studies(json.dumps(data))

    def test_template_uses_escaped_labels(self):
        for category in studio16.CATEGORIES:
            with self.subTest(category=category):
                data = sample(category)
                data["heading"] = "<script>alert(1)</script>"
                parsed = studio16.parse_studies(json.dumps(data))
                doc = studio16.document(parsed,parsed["studies"][0])
                self.assertIn("&lt;script&gt;",doc)
                self.assertNotIn("<script>",doc)
                self.assertIn("default-src 'none'",doc)

    def test_category_specific_content(self):
        expected = {"analytics":"ความคืบหน้าการเรียน","members":"รายชื่อสมาชิก",
                    "learning":"คอร์สแนะนำ","profile":"ข้อมูลส่วนตัว",
                    "hospitality":"เช็คอิน","commerce":"สินค้ายอดนิยม","general":"พื้นที่ทำงาน"}
        for category,text in expected.items():
            with self.subTest(category=category):
                data=studio16.parse_studies(json.dumps(sample(category)))
                self.assertIn(text,studio16.document(data,data["studies"][0]))

if __name__ == "__main__":
    unittest.main()
