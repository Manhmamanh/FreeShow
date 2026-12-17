//! EBU OGraf graphics (`*.ograf.json`): a manifest pointing at a JavaScript module whose default
//! export is a custom element with `load` / `playAction` / `updateAction` / `stopAction` /
//! `customAction`. A small host page is generated next to nothing (in the temp folder): it loads
//! the element and exposes the CasparCG-style `update` / `play` / `next` / `stop` functions the
//! template driver already calls, so an OGraf graphic plays like any HTML template.

use crate::titlemedia::{file_url, Field, TemplateInfo};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// the manifest's own schema id (also the OGraf version)
pub const SCHEMA_V1: &str = "https://ograf.ebu.io/v1/specification/json-schemas/graphics/schema.json";

pub fn is_ograf(path: &str) -> bool {
    path.to_lowercase().ends_with(".ograf.json")
}

/// one custom action the graphic offers
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub id: String,
    pub name: String,
}

/// what the app needs from a manifest
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub main: String,
    /// 1 = play / stop; 0 = plays once by itself; >1 or -1 = has steps (next)
    pub step_count: i64,
    pub real_time: bool,
    /// the data model (JSON schema `properties`)
    pub schema: Value,
    pub actions: Vec<Action>,
}

impl Manifest {
    /// string-like properties in schema order: (key, title, default)
    pub fn text_props(&self) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        let Some(props) = self.schema["properties"].as_object() else { return out };
        for (k, p) in props {
            let kind = p["type"].as_str().unwrap_or("string");
            if !matches!(kind, "string" | "number" | "integer" | "boolean") {
                continue;
            }
            let title = p["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(k).to_string();
            let default = match &p["default"] {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                v => v.to_string(),
            };
            out.push((k.clone(), title, default));
        }
        out
    }

    /// the two properties the name / title boxes fill: the first two string properties
    pub fn name_title_keys(&self) -> (Option<String>, Option<String>) {
        let Some(props) = self.schema["properties"].as_object() else { return (None, None) };
        let mut s = props.iter().filter(|(_, p)| p["type"].as_str().unwrap_or("string") == "string").map(|(k, _)| k.clone());
        (s.next(), s.next())
    }

    /// the fields shown in the title editor (name / title labels plus the other properties)
    pub fn info(&self) -> TemplateInfo {
        let (f0, f1) = self.name_title_keys();
        let mut info = TemplateInfo { description: if self.description.is_empty() { self.name.clone() } else { self.description.clone() }, ..Default::default() };
        for (k, title, default) in self.text_props() {
            if Some(&k) == f0.as_ref() {
                info.f0 = Some(title);
            } else if Some(&k) == f1.as_ref() {
                info.f1 = Some(title);
            } else {
                info.fields.push(Field { id: k, title, value: default });
            }
        }
        info
    }

    pub fn has_steps(&self) -> bool {
        self.step_count > 1 || self.step_count < 0
    }
}

pub fn parse(json: &str) -> Result<Manifest, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("manifest không hợp lệ: {e}"))?;
    let main = v["main"].as_str().unwrap_or_default().trim().to_string();
    if main.is_empty() {
        return Err("manifest thiếu \"main\" (file .mjs của graphic)".into());
    }
    let actions = v["customActions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let id = a["id"].as_str()?.to_string();
            let name = a["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&id).to_string();
            Some(Action { id, name })
        })
        .collect();
    Ok(Manifest {
        id: v["id"].as_str().unwrap_or_default().to_string(),
        name: v["name"].as_str().unwrap_or_default().to_string(),
        description: v["description"].as_str().unwrap_or_default().to_string(),
        main,
        step_count: v["stepCount"].as_i64().unwrap_or(1),
        real_time: v["supportsRealTime"].as_bool().unwrap_or(true),
        schema: v["schema"].clone(),
        actions,
    })
}

pub fn read(path: &str) -> Result<Manifest, String> {
    let json = std::fs::read_to_string(path).map_err(|e| format!("không đọc được {path}: {e}"))?;
    parse(&json)
}

/// the host page for a graphic (see the module docs)
pub fn host_html(m: &Manifest, manifest_path: &str, w: u32, h: u32) -> String {
    let dir = Path::new(manifest_path).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let mut base = file_url(&dir);
    if !base.ends_with('/') {
        base.push('/');
    }
    let (f0, f1) = m.name_title_keys();
    let cfg = serde_json::json!({
        "main": m.main,
        "schema": m.schema,
        "f0": f0,
        "f1": f1,
        "steps": m.step_count,
        "w": w,
        "h": h,
    });
    // the config is JSON inside a <script>: keep "</" from closing it
    let cfg = cfg.to_string().replace("</", "<\\/");
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><base href="{base}">
<style>html,body{{margin:0;padding:0;width:{w}px;height:{h}px;overflow:hidden;background:transparent}}#ograf{{position:absolute;inset:0}}</style>
</head><body><div id="ograf"></div>
<script>
(function(){{
var C={cfg};
var el=null,ready=null,data=null,queue=Promise.resolve();
window.__ografStatus='loading';
function props(){{return (C.schema&&C.schema.properties)||{{}}}}
function defaults(){{var d={{}},p=props();for(var k in p){{if(p[k]&&p[k].default!==undefined)d[k]=p[k].default}}return d}}
function cast(k,v){{var t=(props()[k]||{{}}).type;if(typeof v!=='string')return v;
 if(t==='number'){{var n=parseFloat(v.replace(',','.'));return isNaN(n)?0:n}}
 if(t==='integer'){{var i=parseInt(v,10);return isNaN(i)?0:i}}
 if(t==='boolean')return /^(1|true|yes|on|có|bật)$/i.test(v.trim());return v}}
function toData(input){{var o=input;if(typeof o==='string'){{try{{o=JSON.parse(o)}}catch(e){{o={{}}}}}}o=o||{{}};
 var d={{}},p=props();
 for(var k in o){{if(k==='f0'||k==='f1'||k==='name'||k==='title')continue;if(k in p)d[k]=cast(k,o[k])}}
 if(C.f0&&o.f0!==undefined)d[C.f0]=o.f0;if(C.f1&&o.f1!==undefined)d[C.f1]=o.f1;
 if(Object.keys(p).length===0){{d=o}}
 return d}}
function run(fn){{queue=queue.then(function(){{return ready}}).then(fn).catch(function(e){{console.error(e);window.__ografStatus='error: '+e}});return queue}}
ready=import(new URL(C.main,document.baseURI).href).then(function(mod){{
 var Cls=mod.default||mod.Graphic;if(!Cls)throw new Error('module has no default export');
 var tag='haidangshow-ograf-'+Math.random().toString(36).slice(2,8);
 customElements.define(tag,Cls);el=document.createElement(tag);document.getElementById('ograf').appendChild(el);
 data=defaults();
 return el.load({{data:data,renderType:'realtime',renderCharacteristics:{{resolution:{{width:C.w,height:C.h}},frameRate:30,accessToPublicInternet:true}}}});
}}).then(function(){{window.__ografStatus='ready'}}).catch(function(e){{console.error(e);window.__ografStatus='error: '+e;throw e}});
var playing=false;
window.update=function(input){{var d=toData(input);data=Object.assign({{}},data,d);return run(function(){{return el.updateAction({{data:d}})}})}};
window.play=function(){{playing=true;return run(function(){{return el.playAction({{goto:0}})}})}};
window.next=function(){{return run(function(){{return el.playAction({{delta:1}})}})}};
window.stop=function(){{playing=false;return run(function(){{return el.stopAction({{}})}})}};
window.ografAction=function(id,payload){{return run(function(){{return el.customAction({{id:id,payload:payload===undefined?{{}}:payload}})}})}};
}})();
</script></body></html>"#
    )
}

/// write the host page into the temp folder; returns its path
pub fn write_host(manifest_path: &str, w: u32, h: u32) -> Result<(PathBuf, Manifest), String> {
    let m = read(manifest_path)?;
    let dir = std::env::temp_dir().join("haidangshow-ograf");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // one file per manifest (and size), so two graphics never overwrite each other's host
    use std::hash::{Hash, Hasher};
    let mut hs = std::collections::hash_map::DefaultHasher::new();
    (manifest_path, w, h).hash(&mut hs);
    let path = dir.join(format!("{:016x}.html", hs.finish()));
    std::fs::write(&path, host_html(&m, manifest_path, w, h)).map_err(|e| e.to_string())?;
    Ok((path, m))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOWER: &str = r#"{
      "$schema": "https://ograf.ebu.io/v1/specification/json-schemas/graphics/schema.json",
      "id": "l3rd-name", "name": "Lower 3rd - Name", "main": "lower-third.mjs",
      "stepCount": 2,
      "customActions": [{ "id": "highlight", "name": "Nhấn mạnh" }, { "id": "x" }],
      "schema": { "type": "object", "properties": {
          "name": { "type": "string", "title": "Họ tên", "default": "John Doe" },
          "role": { "type": "string", "title": "Chức danh" },
          "score": { "type": "number", "title": "Điểm", "default": 3 },
          "logo": { "type": "object" },
          "headline": { "type": "string", "title": "Tiêu đề phụ" }
      } },
      "supportsRealTime": true, "supportsNonRealTime": false
    }"#;

    #[test]
    fn reads_a_manifest() {
        let m = parse(LOWER).unwrap();
        assert_eq!(m.main, "lower-third.mjs");
        assert!(m.has_steps());
        assert_eq!(m.actions, vec![Action { id: "highlight".into(), name: "Nhấn mạnh".into() }, Action { id: "x".into(), name: "x".into() }]);
        assert_eq!(m.name_title_keys(), (Some("name".into()), Some("role".into())));
        let info = m.info();
        assert_eq!(info.f0.as_deref(), Some("Họ tên"));
        assert_eq!(info.f1.as_deref(), Some("Chức danh"));
        // objects are left to their defaults
        // in the manifest's own order (not sorted by key)
        assert_eq!(info.fields, vec![Field { id: "score".into(), title: "Điểm".into(), value: "3".into() }, Field { id: "headline".into(), title: "Tiêu đề phụ".into(), value: String::new() }]);
        assert!(parse(r#"{"id":"a"}"#).is_err());
        assert!(is_ograf("/x/Lower.OGRAF.json") && !is_ograf("/x/a.json"));
    }

    #[test]
    fn host_page_keeps_the_config_inside_its_script() {
        let mut m = parse(LOWER).unwrap();
        m.description = "</script><b>".into();
        m.schema["properties"]["name"]["default"] = "</script>".into();
        let html = host_html(&m, "/tmp/g/a.ograf.json", 1920, 1080);
        assert_eq!(html.matches("</script>").count(), 1);
        assert!(html.contains("<base href=\"file:///tmp/g/\">"));
    }
}
