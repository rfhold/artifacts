use super::*;
use bigdecimal::BigDecimal;
use std::cmp::Ordering;

fn collection<'a>(schema: &'a RelationalStore, name: &str) -> Result<&'a Collection> {
    schema
        .collections
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| invalid(format!("Unknown collection {name}")))
}

pub(super) fn path(schema: &RelationalStore, key: RecordKey) -> Result<String> {
    collection(schema, &key.collection)?;
    schema::segment(&key.id)?;
    Ok(format!("{}/{}", key.collection, key.id))
}

impl Item {
    pub(super) fn record(&self) -> Result<Record> {
        let (collection, id) = required(self.path.split_once('/'))?;
        Ok(Record {
            key: Some(RecordKey {
                collection: collection.into(),
                id: id.into(),
            }),
            revision: self.revision.clone(),
            fields_json: required(self.data.as_str())?.into(),
        })
    }

    pub(super) fn fields(&self) -> Result<Value> {
        let fields = required(self.data.as_str())?;
        if guest::active() && fields.len() > guest::IPC {
            return Err(guest::oversized());
        }
        serde_json::from_str(fields).map_err(invalid)
    }
}

fn rank(value: &Value) -> u8 {
    match value {
        Value::Null => 0,
        Value::Bool(_) => 1,
        Value::Number(_) => 2,
        Value::String(_) => 3,
        Value::Array(_) => 4,
        Value::Object(_) => 5,
    }
}

fn compare(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::Number(x), Value::Number(y)) => x
            .to_string()
            .parse::<BigDecimal>()
            .ok()
            .cmp(&y.to_string().parse::<BigDecimal>().ok()),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Object(_), Value::Object(_)) | (Value::Array(_), Value::Array(_)) => {
            a.to_string().cmp(&b.to_string())
        }
        _ => rank(a).cmp(&rank(b)),
    }
}

fn matches(value: &Value, op: Comparison, expected: &Value) -> bool {
    let order = compare(value, expected);
    match op {
        Comparison::Eq => order.is_eq(),
        Comparison::Ne => !order.is_eq(),
        Comparison::Lt => order.is_lt(),
        Comparison::Le => order.is_le(),
        Comparison::Gt => order.is_gt(),
        Comparison::Ge => order.is_ge(),
        Comparison::Unspecified => false,
    }
}

impl Body {
    pub(super) fn find(&self, req: FindRecordsRequest) -> Result<FindRecordsResponse> {
        require(self.policy.can_list(false, &req.collection))?;
        let schema = self.relational()?;
        let table = collection(&schema, &req.collection)?;
        let root: Value = serde_json::from_str(&table.schema_json).map_err(invalid)?;
        for field in req.filters.iter().map(|p| &p.field).chain(&req.sort_field) {
            if field.is_empty()
                || (root["properties"].get(field).is_none()
                    && root["additionalProperties"] == false)
            {
                return Err(invalid(format!("Unknown field {field}")));
            }
        }
        let mut filters = Vec::new();
        for p in req.filters {
            let op = p.comparison();
            if op == Comparison::Unspecified {
                return Err(invalid("Expected a comparison"));
            }
            filters.push((
                p.field,
                op,
                serde_json::from_str::<Value>(&p.value_json).map_err(invalid)?,
            ));
        }
        let prefix = format!("{}/", table.name);
        let mut rows = Vec::new();
        let guest = guest::active();
        for item in self
            .items
            .iter()
            .filter(|i| i.path.starts_with(&prefix) && self.allows(i, "read"))
        {
            if guest && filters.is_empty() && req.sort_field.is_none() {
                rows.push((item, Value::Null));
                continue;
            }
            let mut fields = item.fields()?;
            if filters
                .iter()
                .all(|(k, op, v)| fields.get(k).is_some_and(|field| matches(field, *op, v)))
            {
                let sort = req.sort_field.as_ref().map_or(Value::Null, |key| {
                    fields.get_mut(key).map(Value::take).unwrap_or_default()
                });
                rows.push((item, sort));
            }
        }
        rows.sort_by(|(a, x), (b, y)| {
            let ids = a.path.cmp(&b.path);
            let order = req.sort_field.as_ref().map_or(ids, |_| compare(x, y));
            (if req.descending {
                order.reverse()
            } else {
                order
            })
            .then(ids)
        });
        let (rows, next_cursor) = page(rows, &req.cursor, req.limit, |r| &r.0.path)?;
        if guest {
            let mut budget = guest::Budget::reply();
            budget.page(rows.len(), &next_cursor)?;
            for (item, _) in &rows {
                budget.record(item)?;
            }
        }
        let records = rows
            .into_iter()
            .map(|(i, _)| i.record())
            .collect::<Result<_>>()?;
        Ok(FindRecordsResponse {
            records,
            next_cursor,
        })
    }

    pub(super) fn related(
        &self,
        req: ListRelatedRecordsRequest,
    ) -> Result<ListRelatedRecordsResponse> {
        use list_related_records_request::Direction;
        let schema = self.relational()?;
        let key = required(req.record)?;
        let item = self.readable(&path(&schema, key.clone())?)?;
        let mut rows = Vec::new();
        match required(req.direction)? {
            Direction::Relationship(name) => {
                let r = schema
                    .relationships
                    .iter()
                    .find(|r| r.name == name && r.from_collection == key.collection)
                    .ok_or_else(|| invalid("Unknown relationship"))?;
                for id in schema::targets(r, &item.fields()?)? {
                    if let Ok(row) = self.readable(&format!("{}/{id}", r.to_collection)) {
                        rows.push(row);
                    }
                }
            }
            Direction::Inverse(name) => {
                let r = schema
                    .relationships
                    .iter()
                    .find(|r| schema::inverse(r) == name && r.to_collection == key.collection)
                    .ok_or_else(|| invalid("Unknown inverse"))?;
                let prefix = format!("{}/", r.from_collection);
                for source in self
                    .items
                    .iter()
                    .filter(|i| i.path.starts_with(&prefix) && self.allows(i, "read"))
                {
                    if schema::targets(r, &source.fields()?)?.contains(&key.id.as_str()) {
                        rows.push(source)
                    }
                }
                rows.sort_by_key(|i| &i.path);
            }
        }
        let (rows, next_cursor) = page(rows, &req.cursor, req.limit, |i| &i.path)?;
        let records = rows.into_iter().map(Item::record).collect::<Result<_>>()?;
        Ok(ListRelatedRecordsResponse {
            records,
            next_cursor,
        })
    }

    pub(super) fn apply(&mut self, mutations: Vec<Mutation>) -> Result<Vec<Record>> {
        use mutation::Action;
        if mutations.is_empty() {
            return Err(invalid("Expected at least one mutation"));
        }
        let schema = self.relational()?;
        let mut written = Vec::new();
        let mut budget = guest::active().then(guest::Budget::reply);
        let mut touched = std::collections::HashSet::new();
        for mutation in mutations {
            match required(mutation.action)? {
                Action::Put(put) => {
                    let path = path(&schema, required(put.key)?)?;
                    require(touched.insert(path.clone()))?;
                    let prior = if put.expected_revision.is_some() {
                        Some(self.readable(&path)?)
                    } else {
                        None
                    };
                    let mut item = Item::new(path.clone(), Value::String(put.fields_json));
                    self.policy.prepare(&mut item, prior)?;
                    let index = self.check(&path, put.expected_revision.as_deref())?;
                    if let Some(budget) = &mut budget {
                        budget.record(&item)?;
                    }
                    written.push(item.record()?);
                    self.replace(index, item);
                }
                Action::Delete(delete) => {
                    let path = path(&schema, required(delete.key)?)?;
                    require(
                        touched.insert(path.clone())
                            && self.item(&path).is_ok_and(|i| self.allows(i, "delete")),
                    )?;
                    self.delete(&path, &delete.expected_revision)?;
                }
            }
        }
        // Check references against the final snapshot so a batch can create cycles.
        for item in &self.items {
            if let Some(parent) = item.guard()["parent"].as_str() {
                require(self.item(parent).is_ok())?;
            }
            if !touched.contains(&item.path) {
                continue;
            }
            require(self.parents_allowed(item))?;
            let (collection, _) = required(item.path.split_once('/'))?;
            for r in schema
                .relationships
                .iter()
                .filter(|r| r.from_collection == collection)
            {
                for id in schema::targets(r, &item.fields()?)? {
                    let target = format!("{}/{id}", r.to_collection);
                    self.readable(&target)?;
                }
            }
        }
        schema::validate(&schema, &self.items).map_err(|e| {
            if self.items.iter().all(|item| self.allows(item, "read")) {
                e
            } else {
                invalid("Invalid store mutation")
            }
        })?;
        if self.schema.is_null() {
            self.schema = schema::encode(schema)?
        }
        Ok(written)
    }
}
