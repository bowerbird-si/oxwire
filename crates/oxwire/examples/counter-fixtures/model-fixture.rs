use oxwire::{Model, Models, WireModel, prelude::*};

struct Row(u64);

impl WireModel for Row {
    type Key = u64;

    fn wire_key(&self) -> u64 {
        self.0
    }

    async fn load(key: u64) -> Result<Option<Self>> {
        Ok((1..=2).contains(&key).then_some(Self(key)))
    }
}

impl Row {
    fn title(&self) -> &'static str {
        match self.0 {
            1 => "First",
            _ => "Second",
        }
    }
}

#[oxwire::component(view = "counter-fixture::model-panel")]
#[derive(Serialize, Deserialize, Default)]
pub struct ModelPanel {
    primary: Option<Model<Row>>,
    rows: Models<Row>,
}

#[oxwire::actions]
impl ModelPanel {
    pub fn mount(&mut self) {
        self.primary = Some(Model::new(Row(1)));
        self.rows = Models::from_rows([Row(2), Row(1)]);
    }

    pub fn swap(&mut self) -> Result<()> {
        self.primary = Some(
            self.rows
                .entries()
                .first()
                .ok_or_else(|| laravel::abort(500))?
                .clone(),
        );
        Ok(())
    }

    fn with(&self) -> Result<Value> {
        let title = self
            .primary
            .as_ref()
            .map(|row| row.get().map(Row::title))
            .transpose()?;
        let collection = self
            .rows
            .entries()
            .iter()
            .map(|row| row.get().map(Row::title))
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"title":title, "collection":collection.join(", ")}))
    }
}

#[derive(Serialize)]
struct Draft {
    id: u64,
    title: &'static str,
    secret: &'static str,
}

impl WireModel for Draft {
    type Key = u64;

    fn wire_key(&self) -> u64 {
        self.id
    }

    async fn load(key: u64) -> Result<Option<Self>> {
        Ok((key == 1).then_some(Self {
            id: key,
            title: "First",
            secret: "private draft",
        }))
    }
}

struct Editable;

impl oxwire::LegacyPolicy for Editable {
    fn rules() -> oxwire::LegacyRules {
        oxwire::LegacyRules::default().field("title", [laravel::validation::Rule::required()])
    }
}

#[oxwire::component(view = "counter-fixture::legacy-panel")]
#[derive(Serialize, Deserialize, Default)]
pub struct LegacyPanel {
    draft: Option<oxwire::LegacyModel<Draft, Editable>>,
}

#[oxwire::actions]
impl LegacyPanel {
    pub async fn mount(&mut self) -> Result<()> {
        self.draft = Some(oxwire::LegacyModel::new(
            Draft::load(1).await?.ok_or_else(|| laravel::abort(404))?,
        )?);
        Ok(())
    }

    pub fn save(&mut self) {}

    fn with(&self) -> Result<Value> {
        let draft = self.draft.as_ref().ok_or_else(|| laravel::abort(404))?;
        Ok(json!({"title": draft.attributes()["title"]}))
    }
}
