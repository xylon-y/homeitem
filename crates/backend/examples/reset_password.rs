//! 运维离线重置密码：生成 Argon2id 哈希并直接更新数据库中的密码哈希与 token_version。
//!
//! 构建：`cargo build --release -p backend --example reset_password`
//! 用法：`reset_password <数据库路径> <用户名|邮箱> <新密码>`
//!
//! 说明：密码修改后 token_version 自增，旧 JWT 立即失效；请先停止服务或确保没有写事务。
use std::env;

use backend::auth::password;
use backend::db::repo::users;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() != 4 {
        eprintln!("用法: {} <数据库路径> <用户名|邮箱> <新密码>", args[0]);
        std::process::exit(2);
    }
    let db_path = &args[1];
    let login = &args[2];
    let new_password = &args[3];

    let hash = match password::hash_password(new_password) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("密码不符合要求: {e}");
            std::process::exit(1);
        }
    };
    let conn = match rusqlite::Connection::open(db_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("打开数据库失败 {db_path}: {e}");
            std::process::exit(1);
        }
    };
    let user = match users::find_by_login(&conn, login) {
        Ok(Some(u)) => u,
        Ok(None) => {
            eprintln!("未找到用户: {login}");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("查询用户失败: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = users::set_password(&conn, &user.id, &hash) {
        eprintln!("更新密码失败: {e}");
        std::process::exit(1);
    }
    let version = users::token_version(&conn, &user.id).unwrap_or(-1);
    println!("已重置用户 {} ({}) 的密码，token_version={}", user.name, user.email, version);
}
