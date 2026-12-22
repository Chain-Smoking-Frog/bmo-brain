//! A brain's layers: what its persona pieces stand in, by position (docs/design.md, 「The three tables」).

use bmo_brain_client::{Layer, LayerChange, LayersQuery, NewLayer, Page};
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};

use super::brains::{brain_of, description, event_scope, given};
use super::{Fault, Held, Store, holding, limit, now, page, publish};

#[derive(FromRow)]
struct LayerRow {
  id: i64,
  brain_id: i64,
  name: String,
  description: String,
  position: i64,
  created_at: i64,
}

/// A layer's columns as a read answers them.
const LAYER_COLUMNS: &str = "id, brain_id, name, description, position, created_at";

impl From<LayerRow> for Layer {
  fn from(row: LayerRow) -> Self {
    Self {
      id: row.id,
      brain_id: row.brain_id,
      name: row.name,
      description: row.description,
      position: row.position,
      created_at: row.created_at,
    }
  }
}

/// A layer of the brain, or why there is none.
pub(crate) async fn layer_of(conn: &mut PgConnection, brain_id: i64, layer_id: i64) -> Held<Layer> {
  let row: Option<LayerRow> =
    sqlx::query_as(&format!("SELECT {LAYER_COLUMNS} FROM layers WHERE brain_id = $1 AND id = $2"))
      .bind(brain_id)
      .bind(layer_id)
      .fetch_optional(&mut *conn)
      .await?;
  row
    .map(Layer::from)
    .ok_or_else(|| Fault::NotFound(format!("Brain {brain_id} has no layer {layer_id}.")))
}

impl Store {
  /// A brain's layers, by position.
  pub async fn layers(&self, brain_id: i64, query: &LayersQuery) -> Held<Page<Layer>> {
    let limit = limit(query.limit)?;
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    let mut sql =
      QueryBuilder::<Postgres>::new(format!("SELECT {LAYER_COLUMNS} FROM layers WHERE brain_id = "));
    sql.push_bind(brain_id);
    if let Some(words) = &query.q {
      let pattern = holding(words);
      sql
        .push(" AND (name ILIKE ")
        .push_bind(pattern.clone())
        .push(" OR description ILIKE ")
        .push_bind(pattern)
        .push(")");
    }
    // The page walks the order the list stands in, position then id, from past the layer last seen.
    if let Some(after) = query.after {
      sql
        .push(" AND (position, id) > (SELECT position, id FROM layers WHERE brain_id = ")
        .push_bind(brain_id)
        .push(" AND id = ")
        .push_bind(after)
        .push(")");
    }
    sql.push(" ORDER BY position, id LIMIT ").push_bind(limit + 1);
    let rows: Vec<LayerRow> = sql.build_query_as().fetch_all(&mut *conn).await?;
    Ok(page(rows.into_iter().map(Layer::from).collect(), limit))
  }

  /// A layer added, or the one standing at its name.
  pub async fn layer_add(&self, brain_id: i64, body: &NewLayer) -> Held<(bool, Layer)> {
    given("name", &body.name)?;
    description(&body.description)?;
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let standing: Option<LayerRow> =
      sqlx::query_as(&format!("SELECT {LAYER_COLUMNS} FROM layers WHERE brain_id = $1 AND name = $2"))
        .bind(brain_id)
        .bind(&body.name)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(row) = standing {
      return Ok((false, row.into()));
    }
    let position = match body.position {
      Some(position) => position,
      None => {
        let last: Option<i64> = sqlx::query_scalar("SELECT MAX(position) FROM layers WHERE brain_id = $1")
          .bind(brain_id)
          .fetch_one(&mut *tx)
          .await?;
        last.map_or(0, |last| last + 1)
      }
    };
    let row: LayerRow = sqlx::query_as(&format!(
      "INSERT INTO layers (brain_id, name, description, position, created_at) VALUES ($1, $2, $3, $4, $5) \
       RETURNING {LAYER_COLUMNS}"
    ))
    .bind(brain_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(position)
    .bind(now())
    .fetch_one(&mut *tx)
    .await?;
    let layer = Layer::from(row);
    publish(&mut tx, "layer.changed", Some(&event_scope(brain_id)), &layer).await?;
    self.commit(tx).await?;
    Ok((true, layer))
  }

  /// One layer.
  pub async fn layer(&self, brain_id: i64, layer_id: i64) -> Held<Layer> {
    layer_of(&mut *self.connection().await?, brain_id, layer_id).await
  }

  /// A layer's description or position changed.
  pub async fn layer_change(&self, brain_id: i64, layer_id: i64, body: &LayerChange) -> Held<Layer> {
    if let Some(words) = &body.description {
      description(words)?;
    }
    let mut tx = self.begin().await?;
    layer_of(&mut tx, brain_id, layer_id).await?;
    let row: LayerRow = sqlx::query_as(&format!(
      "UPDATE layers SET description = COALESCE($3, description), position = COALESCE($4, position) \
       WHERE brain_id = $1 AND id = $2 RETURNING {LAYER_COLUMNS}"
    ))
    .bind(brain_id)
    .bind(layer_id)
    .bind(&body.description)
    .bind(body.position)
    .fetch_one(&mut *tx)
    .await?;
    let layer = Layer::from(row);
    publish(&mut tx, "layer.changed", Some(&event_scope(brain_id)), &layer).await?;
    self.commit(tx).await?;
    Ok(layer)
  }
}
