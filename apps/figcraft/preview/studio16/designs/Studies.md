## Output protocol
Return ONLY a JSON object. Use the user’s language and actual task. Raw JSON is preferred; a single json fence is accepted. Preserve the user’s brand/design-system constraints in the palette and typography, and propose THREE truly distinct compositions of the same product. No CSS, scripts, HTML, URLs, SVG or markup. Character limits: brand 48, heading 95, subheading 180, primaryAction 48, each study name 80 and intent 600. Each color is six-digit hex. Do not invent controls unrelated to the request.

```json
{
  "category": "analytics|members|learning|profile|hospitality|commerce|general",
  "brand": "Product name",
  "heading": "Main heading in requested language",
  "subheading": "Specific, useful context in requested language",
  "primaryAction": "Requested primary button in requested language",
  "locale": "th|en",
  "studies": [
    {"name":"Human-readable design name","direction":"editorial","intent":"Specific composition narrative and interactions","palette":{"background":"#F5F3EF","surface":"#FFFFFF","ink":"#21332B","muted":"#57675E","accent":"#275D4D","accentSoft":"#DFEBE2"},"type":"editorial"},
    {"name":"Human-readable design name","direction":"studio","intent":"Specific composition narrative and interactions","palette":{"background":"#F2F5F9","surface":"#FFFFFF","ink":"#1C344A","muted":"#577187","accent":"#2855AB","accentSoft":"#E1EAFE"},"type":"modern"},
    {"name":"Human-readable design name","direction":"bold","intent":"Specific composition narrative and interactions","palette":{"background":"#F6F2F9","surface":"#FFFFFF","ink":"#21203D","muted":"#635E71","accent":"#643DC1","accentSoft":"#EAE3FA"},"type":"humanist"}
  ]
}
```
Choose category by meaning: analytics for reporting/dashboard, members for people management/table, learning for education/content discovery, profile for editable personal details, hospitality for booking/retreat/hotel, commerce for shop/product discovery. Use general only when no category fits. Exactly three studies, each direction once. Direction controls the actual layout: editorial uses an open typographic hierarchy with top navigation, studio uses an anchored desktop workspace and asymmetric content, bold uses strong focal zoning and compact navigation. Renderers use an appropriate category-specific example dataset and interaction controls (in Thai or English); choose realistic concise title/action vocabulary and avoid vague generic product names. Color contrast of ink and muted against background and surface is mandatory. Use an accessible dark or vivid accent with a white foreground. Adapt visual language to the supplied design system without repeating the same composition. Intent will guide downstream authoring.
