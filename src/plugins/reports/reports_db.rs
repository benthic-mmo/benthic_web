use sqlx::SqlitePool;

#[derive(Debug, sqlx::FromRow)]
pub struct AbuseReportRow {
    pub id: i64,
    pub reporter_id: String,
    pub region_name: String,
    pub abuser_id: Option<String>,
    pub category: i64,
    pub summary: Option<String>,
    pub details: Option<String>,
    pub created_at: String,
    pub status: String,
    pub reviewed_by: Option<String>,
    pub reviewed_at: Option<String>,
}

pub async fn list_reports_page(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
) -> Result<(Vec<AbuseReportRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM abuse_reports")
        .fetch_one(pool)
        .await?;

    let offset = (page.max(1) - 1) * per_page;

    let rows = sqlx::query_as::<_, AbuseReportRow>(
        "  
        SELECT  
            id,  
            reporter_id,  
            region_name,  
            abuser_id,  
            category,  
            summary,  
            details,  
            created_at,  
            status,  
            reviewed_by,  
            reviewed_at  
        FROM abuse_reports  
        ORDER BY created_at DESC  
        LIMIT ? OFFSET ?  
        ",
    )
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;

    Ok((rows, total))
}
