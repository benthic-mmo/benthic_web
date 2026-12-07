use std::fs;
use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=config.yml");
    println!("cargo:rerun-if-changed=site/_config.yml");
    println!("cargo:rerun-if-changed=site/index.html");
    println!("cargo:rerun-if-changed=site/_layouts");
    println!("cargo:rerun-if-changed=site/_includes");
    println!("cargo:rerun-if-changed=site/_data");
    println!("cargo:rerun-if-changed=site/Gemfile");

    let site_dir = Path::new("site");
    let data_dir = site_dir.join("_data");

    let config_contents = fs::read_to_string("config.yml").expect("Failed to read config.yml");

    if !data_dir.exists() {
        fs::create_dir_all(&data_dir).expect("Failed to create site/_data");
    }

    fs::write(data_dir.join("settings.yml"), &config_contents)
        .expect("Failed to write site/_data/settings.yml");

    let gemfile = site_dir.join("Gemfile");
    let vendor_dir = site_dir.join("vendor/bundle");

    if !gemfile.exists() {
        fs::write(
            &gemfile,
            "source \"https://rubygems.org\"\ngem \"jekyll\"\n",
        )
        .expect("Failed to write site/Gemfile");
    }

    if !vendor_dir.exists() {
        let cfg_status = Command::new("bundle")
            .args(["config", "set", "--local", "path", "vendor/bundle"])
            .current_dir(site_dir)
            .status()
            .expect("Failed to run `bundle config` (is ruby/bundler installed?)");
        assert!(cfg_status.success(), "bundle config failed");

        let install_status = Command::new("bundle")
            .arg("install")
            .current_dir(site_dir)
            .status()
            .expect("Failed to run `bundle install`");
        assert!(install_status.success(), "bundle install failed");
    }

    let build_status = Command::new("bundle")
        .args(["exec", "jekyll", "build"])
        .current_dir(site_dir)
        .status()
        .expect("Failed to run `bundle exec jekyll build`");
    assert!(build_status.success(), "Jekyll build failed");
}
