fn main() {
    // A new migration is not part of the previous sqlx macro expansion's file list.
    println!("cargo:rerun-if-changed=../../migrations");
}
