//! Live, read-only Planning Center check (ignored by default). Run with the church's
//! Personal Access Token as `application_id:secret`:
//!
//!   PCO_TOKEN_FILE=/path/to/file cargo test -p proworship-cloud --test pco_live -- --ignored --nocapture
//!
//! Only GET requests are made. Prints counts and item kinds, not plan contents.

use proworship_cloud::pco;

#[tokio::test]
#[ignore = "needs a real Planning Center token"]
async fn imports_the_next_real_plan_and_its_fingerprint_is_stable() {
    let token = std::env::var("PCO_TOKEN_FILE")
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .or_else(|| std::env::var("PCO_TOKEN").ok())
        .map(|t| t.trim().to_string())
        .expect("set PCO_TOKEN_FILE or PCO_TOKEN");

    let service_types = pco::list_service_types(&token)
        .await
        .expect("service types");
    println!("service types: {}", service_types.len());
    assert!(
        !service_types.is_empty(),
        "the account has no service types"
    );

    let mut checked = 0;
    for service_type in &service_types {
        let plans = pco::list_plans(&token, &service_type.id)
            .await
            .expect("plans");
        let Some(plan) = plans.first() else { continue };
        let items = pco::list_plan_items(&token, &service_type.id, &plan.id)
            .await
            .expect("items");
        let project = pco::plan_to_project(plan, &items, "/", &|_| None);
        let headers = project.shows.iter().filter(|e| e.is_header()).count();
        let placeholders = project.shows.iter().filter(|e| e.is_placeholder()).count();
        let (_, total) = proworship_model::plan_timing(&project.shows);
        let arrangements = project
            .shows
            .iter()
            .filter(|e| e.pco_arrangement().is_some())
            .count();
        println!(
            "service type #{}: {} upcoming plans; next plan has {} items -> {} headers, {} placeholders, {} with arrangement, service length {}",
            checked + 1, plans.len(), items.len(), headers, placeholders, arrangements, proworship_model::format_duration(total)
        );
        assert_eq!(project.shows.len(), items.len());

        // Update check: fetching again without changes must not report an update.
        let again = pco::list_plan_items(&token, &service_type.id, &plan.id)
            .await
            .expect("items again");
        assert_eq!(
            pco::plan_fingerprint(&items),
            pco::plan_fingerprint(&again),
            "fingerprint must be stable across fetches"
        );
        checked += 1;
    }
    assert!(checked > 0, "no service type had an upcoming plan to check");
}
