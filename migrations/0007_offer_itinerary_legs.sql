-- 0007: Multi-leg offers — ordered itinerary legs on offers.
-- Mirrors orders.itinerary_legs (0002): JSONB storing the ordered
-- FlightComponent legs (flight_id, flight_number, departure_date, origin,
-- destination, cabin, attribute_combination) for 1..n-leg offers.
-- Legacy offers keep the default empty array; '[]' for them is correct.
ALTER TABLE offers ADD COLUMN IF NOT EXISTS itinerary_legs JSONB NOT NULL DEFAULT '[]';
