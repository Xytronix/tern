//! Tern's compiled translations and startup language selection.

use stencil_i18n::LanguagePref;

stencil_i18n::catalog! {
	domain: "stencil-tern",
	files: [
		"locales/core.toml",
		"locales/prefs.toml",
		"locales/stage.toml",
		"locales/phone.toml",
		"locales/widgets.toml",
		"locales/sqlite.toml",
		"locales/disasm.toml",
		"locales/git.toml",
		"locales/github.toml",
		"locales/github_list.toml",
		"locales/github_pull.toml",
		"locales/github_run.toml",
		"locales/github_tabs.toml",
		"locales/blocks.toml",
		"locales/files_carly.toml",
		"locales/daemon.toml",
		"locales/cli.toml",
		"locales/tour.toml",
	],
}

/// Initializes localization for a live window or CLI, then applies its language
/// preference.
pub fn init_locale(language: &LanguagePref) {
	init();
	#[cfg(native)]
	{
		static INIT: std::sync::Once = std::sync::Once::new();
		INIT.call_once(|| {
			// Native tools do not go through stencil-window's locale bootstrap.
			if stencil_i18n::system_locales().is_empty() {
				stencil_i18n::set_system_locales(stencil_platform::preferred_languages());
				if let Some(fmt) = stencil_platform::number_format() {
					stencil_i18n::set_system_separators(Some(stencil_i18n::NumberSeparators {
						decimal: fmt.decimal,
						group:   fmt.group,
					}));
				}
			}
			if let Some(path) = crate::settings::config_dir().map(|dir| dir.join("locales"))
				&& let Err(error) = stencil_i18n::load_overlay_dir(&path)
				&& error.kind() != std::io::ErrorKind::NotFound
			{
				tracing::warn!(%error, path = %path.display(), "cannot load Tern locale overlays");
			}
		});
	}
	stencil_i18n::apply_preference(language);
}

#[cfg(test)]
mod tests {
	use stencil_i18n::{Locale, with_locale};

	#[test]
	fn catalog_validates() {
		super::CATALOG.validate().unwrap();
	}

	#[test]
	fn shipped_languages_translate_and_unshipped_falls_back_to_english() {
		let locales = super::CATALOG.locales();
		let shell: serde_json::Map<String, serde_json::Value> =
			serde_json::from_str(include_str!("../../tern-web/bootstrap.json")).unwrap();
		assert_eq!(locales.len(), shell.len());
		for locale in &locales {
			let tag = locale.tag();
			assert!(shell.contains_key(tag), "missing browser bootstrap for {tag}");
			assert!(locale.native_name().is_some(), "missing language name for {tag}");
			let label = super::t_for(locale, "language.label");
			assert!(!label.is_empty(), "empty label for {tag}");
			if tag != "en" {
				assert_ne!(label, "Language", "expected translated label for {tag}");
			}
		}
		let arabic = Locale::parse("ar").unwrap();
		assert!(arabic.is_rtl());
		let unshipped = Locale::parse("sw").unwrap();
		assert_eq!(with_locale(unshipped, || super::t("language.label")), "Language");
	}

	/// The translations in `file`, a locale file under `app`: each one's key,
	/// language and text.
	fn translations(file: &str) -> Vec<(String, String, String)> {
		let path = stencil_checkout::crate_dir!().join("..").join(file);
		let text = std::fs::read_to_string(path).expect("a locale file");
		let groups: toml::Table = text.parse().expect("TOML");
		let mut found = Vec::new();
		for (group, messages) in &groups {
			for (name, languages) in messages.as_table().expect("a group") {
				for (language, text) in languages.as_table().expect("a message") {
					let text = text.as_str().expect("a translation");
					found.push((format!("{group}.{name}"), language.clone(), text.to_owned()));
				}
			}
		}
		found
	}

	/// Where a person decides by what a text says, a character that hides or
	/// reorders text draws as a marker, in a translation too: those that can
	/// show there hold none.
	#[test]
	fn translations_in_marked_places_hide_nothing() {
		use stencil_ui::text::{HiddenText, marked};

		let (locales, keys) = (super::CATALOG.locales(), super::CATALOG.keys());
		let mut hiding = Vec::new();
		let mut check = |key: &str| {
			for locale in &locales {
				let text = super::t_for(locale, key);
				let shown = marked(&text, HiddenText::Mark);
				if shown != text {
					hiding.push(format!("{key} {}: {shown}", locale.tag()));
				}
			}
		};
		// The phone's Needs You list draws what happened in a pane and what
		// the pane is called, and Back names the list itself.
		// Cards and banners of what waits on you, and the cards'
		// previews, draw the rest.
		check("phone.attention.needs_you");
		for group in [
			"cli.inbox.",
			"cli.session_pane.",
			"daemon.server_persist.",
			"phone.banners.",
			"stage.needs.",
			"stage.summon.",
		] {
			assert!(keys.iter().any(|key| key.starts_with(group)), "no messages in {group}");
			for key in keys.iter().filter(|key| key.starts_with(group)) {
				check(key);
			}
		}
		// An entry's chips, and the titles Back can name on any sheet.
		for group in [
			"blocks.notebook.",
			"files_carly.file_sheets.",
			"files_carly.files_phone_acts.",
			"git.pages.",
			"phone.",
		] {
			for key in keys.iter().filter(|key| key.starts_with(group)) {
				check(key);
			}
		}

		// The chat's sheets and pickers, with what they are handed to say, the
		// titles its questions are announced by, and its tools, which wait for
		// approval. Its notices, errors and dock draw no markers.
		let chat = [
			"app_answers.cancelled",
			"app_answers.the_sign_in_was_cancelled",
			"app_commands.this_also_signs_you_out_of_the_claude_command_line",
			"app_input.permission",
			"app_input.plan",
			"app_input.question",
			"app_session.this_deletes_its_transcript",
			"app_sign_in.run_goose_configure",
			"commands.",
			"counts.agents",
			"model.passthrough",
			"offer.",
			"overlays_ask.",
			"overlays_auth.",
			"overlays_help.",
			"overlays_link.",
			"overlays_permission.",
			"overlays_picker.",
			"overlays_plan.",
			"overlays_roster.",
			"overlays_traffic.",
			"view_tools_",
		];
		// A sheet that asks can hold any kind of node, with the times, links
		// and folded diff lines in it.
		for (file, places) in [
			("tern-acpchat/locales/messages.toml", &chat[..]),
			("tern-surface/locales/kinds.toml", &[""][..]),
			("tern-surface/locales/core.toml", &["clock.", "text."][..]),
			("tern-surface/locales/work-review-patch.toml", &["work_review_patch.lines"][..]),
		] {
			let all = translations(file);
			for &place in places {
				assert!(all.iter().any(|(key, ..)| key.starts_with(place)), "no messages in {place}");
				for (key, language, text) in all.iter().filter(|(key, ..)| key.starts_with(place)) {
					let shown = marked(text, HiddenText::Mark);
					if shown != *text {
						hiding.push(format!("{key} {language}: {shown}"));
					}
				}
			}
		}
		assert!(hiding.is_empty(), "{hiding:#?}");
	}
}
