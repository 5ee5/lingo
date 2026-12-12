//! Inline SVG icons (stroke = currentColor).

use leptos::prelude::*;

macro_rules! icon {
    ($name:ident, $($path:literal),+) => {
        #[component]
        pub fn $name() -> impl IntoView {
            view! {
                <svg
                    class="icon"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="2"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    aria-hidden="true"
                >
                    $(<path d=$path/>)+
                </svg>
            }
        }
    };
}

icon!(
    Flame,
    "M12 22c4 0 7-2.7 7-6.8 0-3.2-2-5.6-3.6-7.4-.4 1.9-1.4 3.2-2.7 3.9.3-3.4-1.2-6.6-4.2-8.7.1 3.4-1.6 5.6-3 7.4C4.4 12 4 13.4 4 15.2 4 19.3 8 22 12 22z"
);
icon!(
    Snowflake,
    "M12 2v20",
    "M4.9 6.5l14.2 11",
    "M4.9 17.5l14.2-11",
    "M9 3.5l3 2.5 3-2.5",
    "M9 20.5l3-2.5 3 2.5"
);
icon!(Check, "M5 12.5l4.5 4.5L19 7.5");
icon!(
    Speaker,
    "M4 9.5h3.5L12 5.5v13l-4.5-4H4z",
    "M15.5 9a4 4 0 0 1 0 6",
    "M18 6.5a7.5 7.5 0 0 1 0 11"
);
icon!(
    Mic,
    "M12 3a3 3 0 0 1 3 3v6a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3z",
    "M5.5 11a6.5 6.5 0 0 0 13 0",
    "M12 17.5V21"
);
icon!(Stop, "M7 7h10v10H7z");
icon!(Close, "M6 6l12 12", "M18 6L6 18");
icon!(Bolt, "M13 2.5L5 13.5h6l-1 8 8-11h-6z");
icon!(Copy, "M9 9h11v11H9z", "M5 15V4h11");
icon!(Flag, "M5 21V4", "M5 4h11l-2 4 2 4H5");
