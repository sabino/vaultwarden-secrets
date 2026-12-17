terraform {
  backend "pg" { schema_name = "seed" }
  required_version = ">= 1.11.0, < 2.0.0"
  required_providers {
    vaultwarden = {
      source  = "ottramst/vaultwarden"
      version = "= 0.8.0"
    }
  }
}
variable "admin" {
  type      = string
  ephemeral = true
  sensitive = true
}
variable "operator_password" {
  type      = string
  ephemeral = true
  sensitive = true
}
provider "vaultwarden" {
  endpoint    = var.endpoint
  admin_token = var.admin
}
resource "vaultwarden_account_register" "ops" {
  email               = "operator@example.invalid"
  name                = "Provisioner"
  password_wo         = var.operator_password
  password_wo_version = 1
}
variable "endpoint" { type = string }
