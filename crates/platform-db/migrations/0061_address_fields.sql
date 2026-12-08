-- Address fields (ADR 0041): a postal address stored as one JSON object on
-- the record (street lines, locality, region, postcode, an ISO 3166-1
-- alpha-2 country and optional coordinates). The engine validates every
-- part before any backend sees it, and indexes the locality, region,
-- postcode and country through the existing record index, one row per
-- part, so no new table is needed and the tenant tables' forced row-level
-- security and policies stay as they are. An address is never unique.
ALTER TABLE field_definitions DROP CONSTRAINT field_definitions_field_type_check;
ALTER TABLE field_definitions ADD CONSTRAINT field_definitions_field_type_check CHECK (field_type IN (
    'text', 'long_text', 'email', 'phone', 'url', 'number', 'currency', 'percent',
    'boolean', 'date', 'date_time', 'picklist', 'multi_picklist', 'lookup', 'formula',
    'master_detail', 'rollup', 'related_to', 'text_list', 'address'));
ALTER TABLE field_definitions ADD CONSTRAINT field_definitions_address_check
    CHECK (field_type <> 'address' OR NOT unique_value);
