use super::*;

pub(super) struct Data<'a> {
    pub settings: PageSettings,
    pub crop: PageBox,
    pub resources: Option<&'a Object>,
    pub group: Option<&'a Object>,
    pub contents: Option<&'a Object>,
    pub(super) streams: Vec<(ObjectId, &'a Stream)>,
}
fn get<'a>(dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    dict.get(key).ok().filter(|x| !x.is_null())
}
pub(super) fn resolve<'a>(pdf: &'a lopdf::Document, o: &'a Object) -> Result<&'a Object> {
    Ok(pdf.dereference(o).map_err(malformed)?.1)
}
fn rect(pdf: &lopdf::Document, o: &Object) -> Result<PageBox> {
    let a = resolve(pdf, o)?.as_array().map_err(malformed)?;
    let [x1, y1, x2, y2] = a.as_slice() else {
        return Err(invalid("invalid PDF box"));
    };
    let number = |v| resolve(pdf, v)?.as_float().map_err(malformed);
    let (x1, y1, x2, y2) = (number(x1)?, number(y1)?, number(x2)?, number(y2)?);
    if ![x1, y1, x2, y2].iter().all(|v| v.is_finite()) {
        return Err(invalid("invalid PDF coordinates"));
    }
    Ok(PageBox::new(x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)))
}
pub(super) fn attributes<'a>(
    pdf: &'a lopdf::Document,
    page: &'a Dictionary,
) -> Result<(PageSettings, Option<&'a Object>)> {
    let mut current = page;
    let (mut media, mut crop, mut rotate, mut resources) = (None, None, None, None);
    // index() has already checked the complete immutable parent chain.
    loop {
        media = media.or_else(|| get(current, b"MediaBox"));
        crop = crop.or_else(|| get(current, b"CropBox"));
        rotate = rotate.or_else(|| get(current, b"Rotate"));
        resources = resources.or_else(|| get(current, b"Resources"));
        let Some(parent) = get(current, b"Parent") else {
            break;
        };
        let parent = parent.as_reference().map_err(malformed)?;
        current = pdf.get_dictionary(parent).map_err(malformed)?;
    }
    let media = rect(pdf, media.ok_or_else(|| invalid("missing MediaBox"))?)?;
    let crop = crop.map(|v| rect(pdf, v)).transpose()?.unwrap_or(media);
    let optional = |key: &[u8]| get(page, key).map(|o| rect(pdf, o)).transpose();
    let settings = PageSettings::new(media)
        .with_crop_box(Some(crop))
        .with_art_box(optional(b"ArtBox")?)
        .with_bleed_box(optional(b"BleedBox")?)
        .with_trim_box(optional(b"TrimBox")?);
    let rotation = rotate
        .map(|r| resolve(pdf, r)?.as_i64().map_err(malformed))
        .transpose()?;
    let unit = get(page, b"UserUnit")
        .map(|r| resolve(pdf, r)?.as_float().map_err(malformed))
        .transpose()?
        .unwrap_or(1.);
    let settings = settings.with_rotation(rotation).with_user_unit(unit);
    let settings = settings.with_crop_box(Some(settings.effective_crop()));
    settings.validate()?;
    Ok((settings, resources))
}

impl<'a> Data<'a> {
    pub fn get(pdf: &'a lopdf::Document, id: ObjectId) -> Result<Self> {
        let page = pdf.get_dictionary(id).map_err(malformed)?;
        let (settings, resources) = attributes(pdf, page)?;
        let group = get(page, b"Group");
        let contents = get(page, b"Contents");
        let mut streams = Vec::new();
        if let Some(o) = contents {
            let append = |v: &'a Object| -> Result<(ObjectId, &'a Stream)> {
                let id = v.as_reference().map_err(malformed)?;
                let stream = pdf
                    .get_object(id)
                    .and_then(Object::as_stream)
                    .map_err(malformed)?;
                if stream.dict.has(b"F") {
                    return Err(invalid("external PDF stream"));
                }
                Ok((id, stream))
            };
            match resolve(pdf, o)? {
                Object::Array(items) => {
                    for item in items {
                        streams.push(append(item)?);
                    }
                }
                _ => streams.push(append(o)?),
            }
        }
        Ok(Self {
            settings,
            crop: settings.effective_crop(),
            resources,
            group,
            contents,
            streams,
        })
    }
    pub fn single(&self) -> Option<&'a Stream> {
        match self.streams.as_slice() {
            [(_, s)] => Some(*s),
            _ => None,
        }
    }
    pub fn matrix(&self) -> Result<([f32; 6], [f32; 2])> {
        let PageBox { x1, y1, x2, y2 } = self.crop;
        let u = self.settings.user_unit();
        let s = self.settings.visible_size()?;
        let m = match self.settings.rotation() {
            0 => [u, 0., 0., u, -u * x1, -u * y1],
            90 => [0., -u, u, 0., -u * y1, u * x2],
            180 => [-u, 0., 0., -u, u * x2, u * y2],
            _ => [0., u, -u, 0., u * y2, -u * x1],
        };
        if !m.into_iter().all(encodable_coordinate) {
            return Err(invalid("unencodable PDF page matrix"));
        }
        Ok((m, s))
    }
}

// A tolerant iterator can skip a broken child and silently change every
// subsequent page number. Validate the tree without relying on Count for allocation.
pub(super) fn index(input: &lopdf::Document, mut tree: PageTreeLimits) -> Result<Vec<ObjectId>> {
    tree.charge(1, 1)?;
    let root = input
        .catalog()
        .and_then(|d| d.get(b"Pages"))
        .and_then(Object::as_reference)
        .map_err(malformed)?;
    if get(input.get_dictionary(root).map_err(malformed)?, b"Parent").is_some() {
        return Err(invalid("root Pages node has a parent"));
    }
    let mut children = |id, level| {
        let pages = input.get_dictionary(id).map_err(malformed)?;
        if !pages.has_type(b"Pages") {
            return Err(invalid("invalid page tree node"));
        }
        let kids = pages
            .get_deref(b"Kids", input)
            .and_then(Object::as_array)
            .map_err(malformed)?;
        tree.charge(kids.len(), level)?;
        Ok(kids.iter())
    };
    let mut stack = vec![(root, children(root, 2)?)];
    let mut seen = std::collections::HashSet::from([root]);
    let mut result = Vec::new();
    while let Some((parent, kids)) = stack.last_mut() {
        let Some(kid) = kids.next() else {
            stack.pop();
            continue;
        };
        let id = kid.as_reference().map_err(malformed)?;
        if !seen.insert(id) {
            return Err(invalid("repeated or cyclic PDF page node"));
        }
        let child = input.get_dictionary(id).map_err(malformed)?;
        if child
            .get(b"Parent")
            .and_then(Object::as_reference)
            .map_err(malformed)?
            != *parent
        {
            return Err(invalid("incorrect page parent"));
        }
        if child.has_type(b"Page") {
            result.push(id);
        } else {
            stack.push((id, children(id, stack.len() + 2)?));
        }
    }
    Ok(result)
}
