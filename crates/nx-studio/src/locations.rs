//! Location overrides apply to a sidecar group. Embedded EXIF stays read-only.
use crate::catalog::{Catalog, Filter};
use anyhow::Result;
use exif::{Exif, In, Tag, Value as Field};
use nx_contract::Gps;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn angle(exif: &Exif, tag: Tag, reference: Tag, positive: u8, negative: u8) -> Option<i64> {
    let Field::Rational(dms) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    let [degrees, minutes, seconds] = dms.as_slice() else {
        return None;
    };
    let (d, m, s) = (degrees.to_f64(), minutes.to_f64(), seconds.to_f64());
    if !d.is_finite() || !(0.0..60.0).contains(&m) || !(0.0..60.0).contains(&s) {
        return None;
    }
    let Field::Ascii(sign) = &exif.get_field(reference, In::PRIMARY)?.value else {
        return None;
    };
    let multiplier = match sign.first()?.as_slice() {
        [v] if *v == positive => 1,
        [v] if *v == negative => -1,
        _ => return None,
    };
    Some(multiplier * ((d + m / 60. + s / 3600.) * 1_000_000.).round() as i64)
}

pub(crate) fn embedded(exif: &Exif, record: &mut Value) {
    let lat = angle(exif, Tag::GPSLatitude, Tag::GPSLatitudeRef, b'N', b'S');
    let lon = angle(exif, Tag::GPSLongitude, Tag::GPSLongitudeRef, b'E', b'W');
    if let Some(gps) = lat.zip(lon).and_then(|(y, x)| Gps::new(y, x).ok()) {
        record["coordinates"] = json!(gps.to_string());
    }
    if let Some(Field::Rational(v)) = exif
        .get_field(Tag::GPSImgDirection, In::PRIMARY)
        .map(|f| &f.value)
    {
        if let Some(value) = v
            .first()
            .map(|r| r.to_f64())
            .filter(|d| (0.0..360.0).contains(d))
        {
            record["direction"] = json!(value);
        }
    }
}

fn effective(doc: &Value, exif: &Value) -> Option<Gps> {
    if doc["hideGps"] == "1" {
        return None;
    }
    Gps::parse(doc.get("gps").unwrap_or(&exif["coordinates"]).as_str()?).ok()
}
pub(crate) fn location(doc: &Value, exif: &Value) -> Value {
    let heading = if doc["hideHeading"] == "1" || doc["hideGps"] == "1" {
        Value::Null
    } else {
        exif["direction"].clone()
    };
    json!({"gps":effective(doc,exif).map(|point|point.to_string()),"heading":heading})
}

pub(crate) fn overrides_exif(doc: &Value) -> bool {
    doc.get("gps").is_some() || doc["hideGps"] == "1" || doc["hideHeading"] == "1"
}

impl Catalog {
    /// Aggregate the entire filtered index. A drill-down returns one bounded page
    /// and the file offsets in the current catalog sort order.
    pub fn locations(&self, filter: &Filter, selected: Option<i64>, skip: usize) -> Result<Value> {
        self.with_selection(filter,|conditions,order,args|{
            let sql=format!("SELECT f.path,f.document,f.exif,f.problem IS NULL{conditions} ORDER BY {order}");
            let mut statement=self.db.prepare(&sql)?;
            let mut rows=statement.query(args)?;
            let mut cells=BTreeMap::<i64,(usize,i64,i64)>::new();
            let mut entries=vec![];
            let (mut total,mut placed)=(0usize,0usize);
            while let Some(row)=rows.next()?{
                let index=total;
                total+=1;
                // A broken or unsupported sidecar might contain a privacy override.
                if !row.get::<_,bool>(3)?{continue}
                let doc=serde_json::from_str::<Value>(&row.get::<_,String>(1)?)?;
                let exif=serde_json::from_str::<Value>(&row.get::<_,String>(2)?)?;
                let Some(point)=effective(&doc,&exif) else{continue};
                let (lat,lon)=(i64::from(point.latitude()),i64::from(point.longitude()));
                let cell=((90_000_000-lat)/20_000_000).min(8)*18+((180_000_000+lon)/20_000_000).min(17);
                let entry=cells.entry(cell).or_default();
                if selected==Some(cell)&&entry.0>=skip&&entries.len()<48{
                    entries.push(json!({"index":index,"path":row.get::<_,String>(0)?,"gps":point.to_string()}));
                }
                entry.0+=1;
                entry.1+=lat;
                entry.2+=lon;
                placed+=1;
            }
            let markers:Vec<_>=cells.into_iter().map(|(id,(count,lat,lon))|json!({
                "id":id,"count":count,"lat":lat as f64/count as f64/1e6,"lon":lon as f64/count as f64/1e6
            })).collect();
            Ok(json!({"markers":markers,"entries":entries,"selected":selected,"offset":skip,"total":total,"placed":placed}))
        })
    }
}
