class Money(c: String, a: Long) extends Ordered[Money]:
  // currency and amount in cents

  def compare(that: Money): Int = that match
    case m: Money if m.currency == currency =>
      if (amount < m.amount) -1
      else if (amount == m.amount && cents == m.cents) 0
      else 1

    case _ => sys.error("cannot compare " + that + " in another currency")
  end compare
end Money
