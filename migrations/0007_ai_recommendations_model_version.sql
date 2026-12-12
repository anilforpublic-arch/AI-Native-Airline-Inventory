-- Add model_version column to ai_recommendations table
-- PRD §5.2.14 / OpenAPI AIRecommendation carries model_version

ALTER TABLE ai_recommendations ADD COLUMN IF NOT EXISTS model_version TEXT;
