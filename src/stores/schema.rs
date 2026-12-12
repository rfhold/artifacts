use super::*;
use std::collections::{HashMap, HashSet};

const CARDINALITIES: [&str; 5] = [
    "",
    "one-to-one",
    "many-to-one",
    "one-to-many",
    "many-to-many",
];

pub(super) fn encode(schema: RelationalStore) -> Result<Value> {
    let mut collections = Vec::new();
    for collection in schema.collections {
        collections.push(
            json!({"name":collection.name,"indexedFields":collection.indexed_fields,
            "schema":serde_json::from_str::<Value>(&collection.schema_json).map_err(invalid)?}),
        );
    }
    let mut relationships = Vec::new();
    for r in schema.relationships {
        let mut value = serde_json::to_value(&r).map_err(internal)?;
        value["cardinality"] = json!(required(CARDINALITIES.get(r.cardinality as usize))?);
        if r.inverse.is_none() {
            value.as_object_mut().unwrap().remove("inverse");
        }
        relationships.push(value);
    }
    Ok(json!({"collections":collections,"relationships":relationships}))
}

pub(super) fn decode(value: &Value, items: &[Item]) -> Result<RelationalStore> {
    if value.is_null() {
        return infer(items);
    }
    let mut schema = RelationalStore::default();
    for c in required(value["collections"].as_array())? {
        schema.collections.push(Collection {
            name: required(c["name"].as_str())?.into(),
            schema_json: c["schema"].to_string(),
            indexed_fields: serde_json::from_value(c["indexedFields"].clone()).map_err(invalid)?,
        });
    }
    for r in required(value["relationships"].as_array())? {
        let mut r = r.clone();
        let index = required(CARDINALITIES.iter().position(|&s| r["cardinality"] == s))?;
        r["cardinality"] = json!(index);
        schema
            .relationships
            .push(serde_json::from_value(r).map_err(invalid)?);
    }
    Ok(schema)
}

// Match schemaFor in web/src/lib/stores/schema.ts for pre-schema documents.
fn infer(items: &[Item]) -> Result<RelationalStore> {
    let mut collections = std::collections::BTreeMap::new();
    for item in items {
        let (name, _) = required(item.path.split_once('/'))?;
        let properties = collections.entry(name).or_insert_with(|| json!({}));
        let data = item.fields()?;
        for (key, value) in required(data.as_object())? {
            let kind = match value {
                Value::Null => "null",
                Value::Bool(_) => "boolean",
                Value::Number(_) => "number",
                Value::String(_) => "string",
                Value::Array(_) => "array",
                Value::Object(_) => "object",
            };
            properties[key] = if properties
                .get(key)
                .is_some_and(|field| field["type"] != kind)
            {
                json!({})
            } else {
                json!({"type":kind})
            };
        }
    }
    Ok(RelationalStore {
        collections: collections
            .into_iter()
            .map(|(name, properties)| Collection {
                name: name.into(),
                schema_json:
                    json!({"type":"object","properties":properties,"additionalProperties":false})
                        .to_string(),
                indexed_fields: vec![],
            })
            .collect(),
        relationships: vec![],
    })
}

pub(super) fn segment(s: &str) -> Result<()> {
    if s.trim() != s || matches!(s, "" | "." | "..") || s.contains('/') {
        return Err(invalid(format!("Invalid path segment: {s}")));
    }
    Ok(())
}

pub(super) fn inverse(r: &Relationship) -> String {
    r.inverse
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}.{}", r.from_collection, r.name))
}

pub(super) fn targets<'a>(r: &Relationship, fields: &'a Value) -> Result<Vec<&'a str>> {
    let Some(value) = fields.get(&r.from_field) else {
        return Ok(vec![]);
    };
    if matches!(r.cardinality, 3 | 4) {
        required(value.as_array())?
            .iter()
            .map(|id| required(id.as_str()))
            .collect()
    } else {
        Ok(vec![required(value.as_str())?])
    }
}

pub(super) fn validate(schema: &RelationalStore, items: &[Item]) -> Result<()> {
    let mut definitions = HashMap::new();
    let mut validators = HashMap::new();
    for collection in &schema.collections {
        let name = &collection.name;
        segment(name)?;
        let root: Value = serde_json::from_str(&collection.schema_json).map_err(invalid)?;
        if root["type"] != "object" || root.get("$async").is_some() {
            return Err(invalid(format!("{name}: expected an object schema")));
        }
        let mut indexes = HashSet::new();
        for field in &collection.indexed_fields {
            segment(field)?;
            if root["properties"].get(field).is_none() || !indexes.insert(field) {
                return Err(invalid(format!(
                    "{name}: invalid or duplicate index {field}"
                )));
            }
        }
        if let Some(properties) = root["properties"].as_object() {
            for field in properties.values() {
                if field.get("x-reference").is_some() || field.get("x-uniqueTarget").is_some() {
                    return Err(invalid("Declare references in relationships"));
                }
            }
        }
        let validator = jsonschema::draft7::new(&root).map_err(invalid)?;
        if validators.insert(name.as_str(), validator).is_some() {
            return Err(invalid(format!("Duplicate collection {name}")));
        }
        definitions.insert(name, root);
    }
    let mut names = HashSet::new();
    let mut sources = HashSet::new();
    let mut inverses = HashSet::new();
    for r in &schema.relationships {
        segment(&r.name)?;
        let reverse = inverse(r);
        segment(&reverse)?;
        if !names.insert(&r.name)
            || !sources.insert((&r.from_collection, &r.from_field))
            || !inverses.insert((&r.to_collection, reverse))
        {
            return Err(invalid(format!(
                "{}: duplicate relationship, source field or inverse",
                r.name
            )));
        }
        if !definitions.contains_key(&r.to_collection) {
            return Err(invalid("Unknown relationship target collection"));
        }
        let source = definitions
            .get(&r.from_collection)
            .ok_or_else(|| invalid("Unknown relationship source collection"))?;
        let field = &source["properties"][&r.from_field];
        let compatible = match r.cardinality {
            1 | 2 => field["type"] == "string",
            3 | 4 => field["type"] == "array" && field["items"]["type"] == "string",
            _ => false,
        };
        if !compatible {
            return Err(invalid(format!(
                "{}: incompatible reference field or cardinality",
                r.name
            )));
        }
    }
    let paths: HashSet<_> = items.iter().map(|item| &item.path).collect();
    let mut claimed = HashSet::new();
    for item in items {
        let (collection, id) = required(item.path.split_once('/'))?;
        segment(id)?;
        let validator = validators
            .get(collection)
            .ok_or_else(|| invalid(format!("{collection} still contains records")))?;
        let fields = item.fields()?;
        validator
            .validate(&fields)
            .map_err(|e| invalid(format!("{}: {e}", item.path)))?;
        for r in schema
            .relationships
            .iter()
            .filter(|r| r.from_collection == collection)
        {
            let mut seen = HashSet::new();
            for target in targets(r, &fields)? {
                let path = format!("{}/{target}", r.to_collection);
                if !paths.contains(&path) {
                    return Err(invalid(format!(
                        "{} references missing record {path}",
                        item.path
                    )));
                }
                if !seen.insert(target) {
                    return Err(invalid(format!(
                        "{}: duplicate reference to {path}",
                        item.path
                    )));
                }
                if matches!(r.cardinality, 1 | 3) && !claimed.insert((&r.name, path.clone())) {
                    return Err(invalid(format!("{}: {path} already referenced", r.name)));
                }
            }
        }
    }
    Ok(())
}
