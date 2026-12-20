//! A member's appearance in a workspace (ADR 0047 §8): the theme and the
//! mode they chose, one row per member. The table is tenant-scoped with
//! forced RLS; the member is always the caller, so one member never reads
//! or changes another's row.

use crate::{begin_tenant_tx, DbError};
use sqlx::PgPool;
use uuid::Uuid;

/// The modes a member may choose: the device's setting, light or dark.
pub const APPEARANCE_MODES: [&str; 3] = ["system", "light", "dark"];

/// The longest theme id kept.
pub const MAX_THEME_ID: usize = 300;

/// What a member chose: a theme id, or `None` for the workspace's default,
/// and a mode from [`APPEARANCE_MODES`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberAppearance {
    pub theme: Option<String>,
    pub mode: String,
}

/// The member's appearance in the workspace; `None` when they have not
/// chosen one.
pub async fn member_appearance(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<Option<MemberAppearance>, DbError> {
    let mut tx = begin_tenant_tx(pool, tenant_id).await?;
    let row: Option<(Option<String>, String)> = sqlx::query_as(
        "SELECT theme, mode FROM member_appearance WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row.map(|(theme, mode)| MemberAppearance { theme, mode }))
}

/// Keeps the member's appearance in the workspace, replacing what was
/// kept. `false` when the user is not a member of the workspace, and
/// nothing is kept.
pub async fn set_member_appearance(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    appearance: &MemberAppearance,
) -> Result<bool, DbError> {
    let mut tx = begin_tenant_tx(pool, tenant_id).await?;
    let kept = sqlx::query(
        "INSERT INTO member_appearance (tenant_id, user_id, theme, mode) \
         SELECT m.tenant_id, m.user_id, $3, $4 FROM memberships m \
         WHERE m.tenant_id = $1 AND m.user_id = $2 \
         ON CONFLICT (tenant_id, user_id) DO UPDATE \
         SET theme = EXCLUDED.theme, mode = EXCLUDED.mode, updated_at = now()",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(appearance.theme.as_deref())
    .bind(&appearance.mode)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(kept == 1)
}
