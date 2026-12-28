//! Shared direct-shipment identity; independent of pricing and storage.
use serde_json::Value;

pub fn enabled(order:&Value)->bool{
    order.get("orderType").and_then(Value::as_str)==Some("RETAIL") &&
        order.get("directShipmentVersion").and_then(Value::as_i64)==Some(1)
}
